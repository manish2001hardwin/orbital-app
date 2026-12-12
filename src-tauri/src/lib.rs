mod audio;
mod capture;
mod config;
mod failover;
mod llm;
mod prompt;
mod providers;
mod secrets;
mod sherpa_ffi;
mod shot;
mod stt;

use config::{load_json, save_json, Profile, Settings};
use failover::Candidate;
use prompt::{ConvoLine, Speaker};
use providers::{ModelInfo, FAILOVER_ORDER};
use secrets::Secrets;
use serde::Serialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, State};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_opener::OpenerExt;
use tokio::sync::mpsc::UnboundedReceiver;

const MAX_CONVO_KEPT: usize = 300;
/// If a provider sends nothing within this time, the question moves to the next one.
const FIRST_TOKEN_TIMEOUT: Duration = Duration::from_secs(6);
/// After a transcript that is not clearly a finished question, wait this long for more speech.
const QUESTION_SETTLE: Duration = Duration::from_millis(700);
const BUBBLE: f64 = 72.0;
const BUBBLE_WIDE: f64 = 340.0;
const PANEL_MIN: (f64, f64) = (540.0, 380.0);
const PANEL_DEFAULT: (f64, f64) = (880.0, 660.0);

pub struct AppState {
    settings: Mutex<Settings>,
    profile: Mutex<Profile>,
    convo: Mutex<Vec<ConvoLine>>,
    keys: Mutex<HashMap<String, String>>,
    secrets: Secrets,
    health: failover::Health,
    answer_seq: AtomicU64,
    click_through: AtomicBool,
    collapsed: AtomicBool,
    stt: Mutex<Option<Arc<stt::Stt>>>,
    stt_state: Mutex<(String, String)>,
    capture_stop: Mutex<Option<Arc<AtomicBool>>>,
    capture_status: Mutex<Option<capture::Status>>,
    audio_level: Arc<AtomicU32>,
    last_transcript: Mutex<String>,
    saved_size: Mutex<Option<(u32, u32)>>,
    client: reqwest::Client,
    dir: PathBuf,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn toast(app: &AppHandle, text: impl Into<String>, kind: &str) {
    let _ = app.emit("toast", json!({ "text": text.into(), "kind": kind }));
}

fn push_convo(app: &AppHandle, speaker: Speaker, text: String) {
    let st = app.state::<AppState>();
    let mut c = lock(&st.convo);
    c.push(ConvoLine { speaker, text });
    let len = c.len();
    if len > MAX_CONVO_KEPT {
        c.drain(..len - MAX_CONVO_KEPT);
    }
}

fn persist_settings(st: &AppState) -> Result<(), String> {
    let s = lock(&st.settings).clone();
    save_json(&st.dir.join("settings.json"), &s).map_err(|e| e.to_string())
}

// ───────────────────────────── providers & models ─────────────────────────────

#[derive(Serialize)]
struct ProviderDto {
    id: &'static str,
    label: &'static str,
    key_url: &'static str,
    connected: bool,
    models: Vec<ModelInfo>,
    chosen: Option<String>,
}

#[derive(Serialize)]
struct StateDto {
    providers: Vec<ProviderDto>,
    active_provider: String,
    active_model: String,
    profile: Profile,
    listening: bool,
    stt_state: String,
    stt_message: String,
    device: Option<String>,
    capture_error: Option<String>,
    collapsed: bool,
    click_through: bool,
    version: String,
}

fn snapshot(st: &AppState) -> StateDto {
    let settings = lock(&st.settings).clone();
    let keys = lock(&st.keys);
    let providers = providers::PROVIDERS
        .iter()
        .map(|p| ProviderDto {
            id: p.id,
            label: p.label,
            key_url: p.key_url,
            connected: keys.contains_key(p.id),
            models: settings.model_cache.get(p.id).cloned().unwrap_or_default(),
            chosen: settings.chosen.get(p.id).cloned(),
        })
        .collect();
    let (stt_state, stt_message) = lock(&st.stt_state).clone();
    let (device, capture_error) = match lock(&st.capture_status).clone() {
        Some(capture::Status::Listening(d)) => (Some(d), None),
        Some(capture::Status::Error(e)) => (None, Some(e)),
        None => (None, None),
    };
    StateDto {
        providers,
        active_provider: settings.active_provider,
        active_model: settings.active_model,
        profile: lock(&st.profile).clone(),
        listening: lock(&st.capture_stop).is_some(),
        stt_state,
        stt_message,
        device,
        capture_error,
        collapsed: st.collapsed.load(Ordering::Relaxed),
        click_through: st.click_through.load(Ordering::Relaxed),
        version: env!("CARGO_PKG_VERSION").to_string(),
    }
}

#[tauri::command]
fn get_state(state: State<'_, AppState>) -> StateDto {
    snapshot(&state)
}

#[tauri::command]
async fn connect_provider(app: AppHandle, state: State<'_, AppState>, provider: String, key: String) -> Result<Vec<ModelInfo>, String> {
    let def = providers::def(&provider).ok_or("Unknown provider.")?;
    let key = key.trim().to_string();
    if key.is_empty() {
        return Err("Paste your API key first.".into());
    }
    let models = providers::fetch_models(&state.client, def, def.base_url, &key).await.map_err(|e| e.to_string())?;

    state.secrets.set(def.id, &key);
    lock(&state.keys).insert(def.id.to_string(), key);
    state.health.clear(def.id);
    {
        let mut s = lock(&state.settings);
        s.model_cache.insert(def.id.to_string(), models.clone());
        let keep = s.chosen.get(def.id).filter(|m| models.iter().any(|x| &x.id == *m)).cloned();
        let pick = keep.or_else(|| providers::auto_pick(def.id, &models));
        if let Some(m) = pick {
            s.chosen.insert(def.id.to_string(), m.clone());
            let active_connected = lock(&state.keys).contains_key(&s.active_provider);
            if s.active_provider.is_empty() || !active_connected {
                s.active_provider = def.id.to_string();
                s.active_model = m;
            }
        }
    }
    persist_settings(&state)?;
    let _ = app.emit("state-changed", ());
    Ok(models)
}

#[tauri::command]
fn disconnect_provider(app: AppHandle, state: State<'_, AppState>, provider: String) -> Result<(), String> {
    state.secrets.delete(&provider);
    lock(&state.keys).remove(&provider);
    {
        let mut s = lock(&state.settings);
        s.model_cache.remove(&provider);
        s.chosen.remove(&provider);
        if s.active_provider == provider {
            let keys = lock(&state.keys);
            let next = FAILOVER_ORDER.iter().find(|id| keys.contains_key(**id)).map(|s| s.to_string());
            match next {
                Some(id) => {
                    s.active_model = s.chosen.get(&id).cloned().unwrap_or_default();
                    s.active_provider = id;
                }
                None => {
                    s.active_provider.clear();
                    s.active_model.clear();
                }
            }
        }
    }
    persist_settings(&state)?;
    let _ = app.emit("state-changed", ());
    Ok(())
}

#[tauri::command]
fn select_model(app: AppHandle, state: State<'_, AppState>, provider: String, model: String) -> Result<(), String> {
    if !lock(&state.keys).contains_key(&provider) {
        return Err("Connect this provider first.".into());
    }
    {
        let mut s = lock(&state.settings);
        s.chosen.insert(provider.clone(), model.clone());
        s.active_provider = provider;
        s.active_model = model;
    }
    persist_settings(&state)?;
    let _ = app.emit("state-changed", ());
    Ok(())
}

async fn refresh_all(app: &AppHandle) {
    let st = app.state::<AppState>();
    let connected: Vec<(String, String)> = lock(&st.keys).iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut changed = false;
    for (id, key) in connected {
        let Some(def) = providers::def(&id) else { continue };
        match providers::fetch_models(&st.client, def, def.base_url, &key).await {
            Ok(models) => {
                let mut s = lock(&st.settings);
                if s.model_cache.get(&id) != Some(&models) {
                    s.model_cache.insert(id.clone(), models);
                    changed = true;
                }
            }
            Err(providers::ModelsError::InvalidKey) => {
                st.health.penalize(&id, Duration::from_secs(3600));
                toast(app, format!("{} key was not accepted. Check it in Setup.", def.label), "error");
            }
            Err(_) => {}
        }
    }
    if changed {
        let _ = persist_settings(&st);
        let _ = app.emit("state-changed", ());
    }
}

#[tauri::command]
async fn refresh_models(app: AppHandle) {
    refresh_all(&app).await;
}

#[tauri::command]
fn open_key_page(app: AppHandle, provider: String) -> Result<(), String> {
    let def = providers::def(&provider).ok_or("Unknown provider.")?;
    app.opener().open_url(def.key_url, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_profile(state: State<'_, AppState>, profile: Profile) -> Result<(), String> {
    save_json(&state.dir.join("profile.json"), &profile).map_err(|e| e.to_string())?;
    *lock(&state.profile) = profile;
    Ok(())
}

// ───────────────────────────── answering ─────────────────────────────

/// Models to try, in order: the user's choice first, then every other connected provider.
fn build_candidates(st: &AppState, need_vision: bool) -> Vec<Candidate> {
    let settings = lock(&st.settings).clone();
    let keys = lock(&st.keys).clone();
    let mut order: Vec<String> = Vec::new();
    if keys.contains_key(&settings.active_provider) {
        order.push(settings.active_provider.clone());
    }
    for id in FAILOVER_ORDER {
        if keys.contains_key(*id) && !order.iter().any(|o| o == id) {
            order.push(id.to_string());
        }
    }
    order
        .into_iter()
        .filter_map(|pid| {
            let def = providers::def(&pid)?;
            let key = keys.get(&pid)?.clone();
            let models = settings.model_cache.get(&pid).cloned().unwrap_or_default();
            let preferred: Option<String> = if pid == settings.active_provider {
                Some(settings.active_model.clone())
            } else {
                settings.chosen.get(&pid).cloned()
            }
            .filter(|m| !m.is_empty());
            let model = if need_vision {
                providers::pick_vision(&pid, &models, preferred.as_deref())?
            } else {
                preferred.or_else(|| providers::auto_pick(&pid, &models))?
            };
            Some(Candidate {
                provider: pid,
                label: def.label.to_string(),
                cfg: llm::LlmConfig { wire: def.wire, base_url: def.base_url.to_string(), api_key: key, model },
            })
        })
        .collect()
}

/// Start streaming an answer. Any answer still streaming is superseded.
pub(crate) fn run_answer(app: AppHandle, task: String, label: String, image_b64: Option<String>) -> Result<u64, String> {
    let st = app.state::<AppState>();
    let need_vision = image_b64.is_some();
    let candidates = build_candidates(&st, need_vision);
    if candidates.is_empty() {
        return Err(if need_vision {
            "No connected model can read images. Connect Anthropic, OpenAI or Gemini in Setup.".into()
        } else {
            "Add an API key in Setup first.".into()
        });
    }
    let id = st.answer_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let profile = lock(&st.profile).clone();
    let convo = lock(&st.convo).clone();
    let system = prompt::build_system_prompt(&profile);
    let user = llm::UserMessage { text: prompt::build_task_message(&convo, &task), image_jpeg_b64: image_b64 };

    let _ = app.emit("answer-start", json!({ "id": id, "label": label }));

    tauri::async_runtime::spawn(async move {
        let st = app.state::<AppState>();
        let (a1, a2, a3, a4, a5) = (app.clone(), app.clone(), app.clone(), app.clone(), app.clone());

        let mut on_attempt = move |c: &Candidate| {
            let _ = a1.emit("answer-via", json!({ "id": id, "provider": c.provider, "label": c.label, "model": c.cfg.model }));
        };
        let mut on_switch = move |from: &Candidate, to: &Candidate, reason: failover::FailReason| {
            let _ = a2.emit(
                "provider-switch",
                json!({ "from": from.label, "to": to.label, "reason": reason.human() }),
            );
        };
        let mut on_reset = move || {
            let _ = a3.emit("answer-reset", json!({ "id": id }));
        };
        let mut on_text = move |t: &str| {
            if a4.state::<AppState>().answer_seq.load(Ordering::SeqCst) != id {
                return false;
            }
            let _ = a4.emit("answer-delta", json!({ "id": id, "text": t }));
            true
        };
        let wanted = move || a5.state::<AppState>().answer_seq.load(Ordering::SeqCst) == id;

        let mut hooks = failover::Hooks {
            on_attempt: &mut on_attempt,
            on_switch: &mut on_switch,
            on_reset: &mut on_reset,
            on_text: &mut on_text,
            still_wanted: &wanted,
        };
        let result = failover::run(&st.client, &st.health, candidates, &system, &user, FIRST_TOKEN_TIMEOUT, &mut hooks).await;

        if st.answer_seq.load(Ordering::SeqCst) != id {
            return;
        }
        match result {
            Ok(out) => {
                let (answer, sources) = prompt::split_sources(&out.text);
                if !answer.is_empty() {
                    push_convo(&app, Speaker::Suggestion, answer.clone());
                }
                let _ = app.emit("answer-done", json!({ "id": id, "answer": answer, "sources": sources, "provider": out.provider }));
            }
            Err(e) => {
                eprintln!("answer failed: {}", e.last_detail);
                let _ = app.emit("answer-error", json!({ "id": id, "message": e.message() }));
            }
        }
    });
    Ok(id)
}

#[tauri::command]
fn ask(app: AppHandle, question: String) -> Result<u64, String> {
    let q = question.trim().to_string();
    if q.is_empty() {
        return Err("Type a question first.".into());
    }
    push_convo(&app, Speaker::Interviewer, q.clone());
    run_answer(app, prompt::task_for_question(&q), q, None)
}

#[tauri::command]
fn quick_action(app: AppHandle, action: String) -> Result<u64, String> {
    let task = prompt::task_for_action(&action).ok_or("Unknown action.")?;
    let label = match action.as_str() {
        "what_to_answer" => "What to answer?",
        "shorter" => "Shorter",
        "clarify" => "Clarify",
        "follow_up" => "Follow-up questions",
        "recap" => "Recap",
        _ => "Action",
    };
    run_answer(app, task.to_string(), label.to_string(), None)
}

async fn screenshot_answer_inner(app: AppHandle) {
    let shot = tauri::async_runtime::spawn_blocking(shot::grab).await;
    match shot {
        Ok(Ok(s)) => {
            push_convo(&app, Speaker::Interviewer, "[Screenshot of the screen]".into());
            if let Err(e) = run_answer(app.clone(), prompt::SCREENSHOT_TASK.to_string(), "Screenshot".into(), Some(s.jpeg_b64)) {
                toast(&app, e, "error");
            }
        }
        Ok(Err(e)) => toast(&app, e, "error"),
        Err(e) => toast(&app, format!("Screenshot failed: {e}"), "error"),
    }
}

#[tauri::command]
async fn screenshot_answer(app: AppHandle) {
    screenshot_answer_inner(app).await;
}

#[derive(Serialize)]
struct ShotTest {
    width: u32,
    height: u32,
    kb: usize,
    millis: u128,
    encode_ms: u128,
    preview_b64: String,
}

#[tauri::command]
async fn test_screenshot() -> Result<ShotTest, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let t = std::time::Instant::now();
        let img = shot::capture_primary()?;
        let full = shot::encode(&img, shot::MAX_SIDE, shot::JPEG_QUALITY)?;
        let small = shot::encode(&img, 360, 70)?;
        Ok(ShotTest { width: full.width, height: full.height, kb: full.jpeg_bytes / 1024, millis: t.elapsed().as_millis(), encode_ms: full.encode_ms, preview_b64: small.jpeg_b64 })
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_answer(app: AppHandle, state: State<'_, AppState>) {
    state.answer_seq.fetch_add(1, Ordering::SeqCst);
    let _ = app.emit("answer-cancelled", ());
}

#[tauri::command]
fn clear_conversation(state: State<'_, AppState>) {
    lock(&state.convo).clear();
}

// ───────────────────────────── listening (interviewer only) ─────────────────────────────

fn stop_capture(st: &AppState) {
    if let Some(flag) = lock(&st.capture_stop).take() {
        flag.store(true, Ordering::Relaxed);
    }
    *lock(&st.capture_status) = None;
}

fn start_capture(app: &AppHandle) {
    let st = app.state::<AppState>();
    stop_capture(&st);
    let stop = Arc::new(AtomicBool::new(false));
    let app_status = app.clone();
    let on_status: capture::StatusFn = Arc::new(move |s| {
        let st = app_status.state::<AppState>();
        *lock(&st.capture_status) = Some(s);
        let _ = app_status.emit("state-changed", ());
    });
    let rx = capture::start(stop.clone(), st.audio_level.clone(), on_status);
    *lock(&st.capture_stop) = Some(stop.clone());
    tauri::async_runtime::spawn(pipeline(app.clone(), rx, stop));
    let _ = app.emit("state-changed", ());
}

fn fire_pending(app: &AppHandle, pending: &mut String) {
    let q = std::mem::take(pending).trim().to_string();
    if q.is_empty() || !prompt::looks_like_question(&q) {
        return;
    }
    if let Err(e) = run_answer(app.clone(), prompt::task_for_question(&q), q, None) {
        toast(app, e, "error");
    }
}

async fn pipeline(app: AppHandle, mut rx: UnboundedReceiver<Vec<f32>>, stop: Arc<AtomicBool>) {
    let mut seg = audio::Segmenter::new(16_000);
    let mut pending = String::new();
    let mut deadline: Option<tokio::time::Instant> = None;
    loop {
        let settle = async {
            match deadline {
                Some(d) => tokio::time::sleep_until(d).await,
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            chunk = rx.recv() => {
                let Some(chunk) = chunk else { break };
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                for utterance in seg.push(&chunk) {
                    let st = app.state::<AppState>();
                    let engine = lock(&st.stt).clone();
                    let Some(engine) = engine else { continue }; // model still loading
                    match engine.transcribe(utterance).await {
                        Ok(text) if !stt::is_noise_transcript(&text) => {
                            *lock(&st.last_transcript) = text.clone();
                            push_convo(&app, Speaker::Interviewer, text.clone());
                            let _ = app.emit("transcript", json!({ "text": text }));
                            let auto = lock(&st.settings).auto_answer;
                            if auto {
                                if !pending.is_empty() {
                                    pending.push(' ');
                                }
                                pending.push_str(&text);
                                if pending.trim_end().ends_with('?') {
                                    deadline = None;
                                    fire_pending(&app, &mut pending);
                                } else {
                                    deadline = Some(tokio::time::Instant::now() + QUESTION_SETTLE);
                                }
                            }
                        }
                        Ok(_) => {}
                        Err(e) => toast(&app, e, "error"),
                    }
                }
            }
            _ = settle => {
                deadline = None;
                fire_pending(&app, &mut pending);
            }
        }
    }
}

#[tauri::command]
fn set_listening(app: AppHandle, state: State<'_, AppState>, on: bool) {
    if on {
        start_capture(&app);
    } else {
        stop_capture(&state);
        let _ = app.emit("state-changed", ());
    }
    lock(&state.settings).listen = on;
    let _ = persist_settings(&state);
}

#[derive(Serialize)]
struct Diag {
    level: f32,
    last_transcript: String,
}

#[tauri::command]
fn diagnostics(state: State<'_, AppState>) -> Diag {
    Diag { level: f32::from_bits(state.audio_level.load(Ordering::Relaxed)), last_transcript: lock(&state.last_transcript).clone() }
}

// ───────────────────────────── speech model ─────────────────────────────

/// Where the speech-engine DLL / shared library may live.
pub(crate) fn sherpa_lib_dirs(resource_dir: Option<PathBuf>) -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("ORBITAL_SHERPA_LIB") {
        return vec![PathBuf::from(p)];
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(rd) = resource_dir {
        roots.push(rd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            roots.push(d.to_path_buf());
        }
    }
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("dlls"));
    let mut out = Vec::new();
    for r in roots {
        for sub in ["", "dlls", "resources", "_up_"] {
            out.push(if sub.is_empty() { r.clone() } else { r.join(sub) });
        }
    }
    out
}

/// Where the bundled speech model may live (installer layouts differ slightly).
fn model_dirs(resource_dir: Option<PathBuf>) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = std::env::var_os("ORBITAL_STT_MODEL") {
        return vec![PathBuf::from(p)];
    }
    if let Some(rd) = resource_dir {
        roots.push(rd);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            roots.push(d.to_path_buf());
        }
    }
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")));
    let mut out = Vec::new();
    for r in roots {
        for sub in ["models/parakeet", "resources/models/parakeet", "_up_/models/parakeet"] {
            out.push(r.join(sub));
        }
    }
    out
}

fn set_stt_state(app: &AppHandle, state: &str, message: &str) {
    let st = app.state::<AppState>();
    *lock(&st.stt_state) = (state.to_string(), message.to_string());
    let _ = app.emit("state-changed", ());
}

fn load_stt(app: AppHandle) {
    std::thread::spawn(move || {
        set_stt_state(&app, "loading", "Loading speech model…");
        let dirs = model_dirs(app.path().resource_dir().ok());
        let Some(dir) = stt::find_model_dir(&dirs) else {
            set_stt_state(&app, "error", "Speech model files are missing. Reinstall ORBITAL.");
            return;
        };
        match stt::Stt::start(dir, sherpa_lib_dirs(app.path().resource_dir().ok())) {
            Ok(engine) => {
                *lock(&app.state::<AppState>().stt) = Some(Arc::new(engine));
                set_stt_state(&app, "ready", "");
            }
            Err(e) => set_stt_state(&app, "error", &e),
        }
    });
}

/// Installer self-test (`orbital --selftest <out-file>`): loads the bundled speech model and
/// decodes the bundled sample. Used by CI on the *installed* app to prove the DLLs and model
/// were packaged correctly. Returns the process exit code.
pub fn selftest(out: &str) -> i32 {
    fn run() -> Result<String, String> {
        let dirs = model_dirs(None);
        let dir = stt::find_model_dir(&dirs).ok_or_else(|| format!("model not found; looked in {dirs:?}"))?;
        let root = dir.parent().and_then(|p| p.parent()).ok_or("bad model path")?.to_path_buf();
        let wav = [root.join("selftest").join("speech.wav"), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("selftest").join("speech.wav")]
            .into_iter()
            .find(|p| p.is_file())
            .ok_or("sample audio not found")?;
        let (samples, rate) = stt::read_wav_mono_f32(&wav)?;
        let samples = audio::StreamResampler::new(rate).process(&samples);
        let engine = stt::Stt::start(dir, sherpa_lib_dirs(None))?;
        let text = engine.transcribe_blocking(samples)?;
        let l = text.to_lowercase();
        if l.contains("portrait") && l.contains("phoebe") {
            Ok(format!("OK: {text}"))
        } else {
            Err(format!("unexpected transcript: {text}"))
        }
    }
    let (code, msg) = match run() {
        Ok(m) => (0, m),
        Err(e) => (1, format!("FAIL: {e}")),
    };
    let _ = std::fs::write(out, &msg);
    code
}

// ───────────────────────────── window: bubble, click-through, hotkeys ─────────────────────────────

fn do_collapse(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.collapsed.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        if let Ok(sz) = w.outer_size() {
            *lock(&st.saved_size) = Some((sz.width, sz.height));
        }
        let _ = w.set_min_size(None::<LogicalSize<f64>>);
        let _ = w.set_resizable(false);
        let _ = w.set_size(LogicalSize::new(BUBBLE, BUBBLE));
    }
    let _ = app.emit("collapsed", true);
}

fn do_expand(app: &AppHandle) {
    let st = app.state::<AppState>();
    if !st.collapsed.swap(false, Ordering::SeqCst) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_resizable(true);
        let _ = w.set_min_size(Some(LogicalSize::new(PANEL_MIN.0, PANEL_MIN.1)));
        let saved = *lock(&st.saved_size);
        let (pw, ph) = match saved {
            Some((a, b)) => {
                let _ = w.set_size(PhysicalSize::new(a, b));
                (a as i32, b as i32)
            }
            None => {
                let _ = w.set_size(LogicalSize::new(PANEL_DEFAULT.0, PANEL_DEFAULT.1));
                let scale = w.scale_factor().unwrap_or(1.0);
                ((PANEL_DEFAULT.0 * scale) as i32, (PANEL_DEFAULT.1 * scale) as i32)
            }
        };
        // Keep the expanded panel on the screen the bubble was on.
        if let (Ok(pos), Ok(Some(mon))) = (w.outer_position(), w.current_monitor()) {
            let mp = mon.position();
            let ms = mon.size();
            let x = pos.x.min(mp.x + ms.width as i32 - pw).max(mp.x);
            let y = pos.y.min(mp.y + ms.height as i32 - ph).max(mp.y);
            let _ = w.set_position(PhysicalPosition::new(x, y));
        }
        let _ = w.set_focus();
    }
    let _ = app.emit("collapsed", false);
}

#[tauri::command]
fn collapse(app: AppHandle) {
    do_collapse(&app);
}

#[tauri::command]
fn expand(app: AppHandle) {
    do_expand(&app);
}

/// Widen the bubble window briefly so a notice can show next to it.
#[tauri::command]
fn set_bubble_wide(app: AppHandle, state: State<'_, AppState>, wide: bool) {
    if !state.collapsed.load(Ordering::Relaxed) {
        return;
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.set_size(LogicalSize::new(if wide { BUBBLE_WIDE } else { BUBBLE }, BUBBLE));
    }
}

fn toggle_click_through(app: &AppHandle) {
    let st = app.state::<AppState>();
    if st.collapsed.load(Ordering::Relaxed) {
        return;
    }
    let next = !st.click_through.load(Ordering::Relaxed);
    if let Some(w) = app.get_webview_window("main") {
        if w.set_ignore_cursor_events(next).is_ok() {
            st.click_through.store(next, Ordering::Relaxed);
            let _ = app.emit("click-through", next);
        }
    }
}

fn toggle_bubble(app: &AppHandle) {
    if app.state::<AppState>().collapsed.load(Ordering::Relaxed) {
        do_expand(app);
    } else {
        do_collapse(app);
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }
                    let mods = Modifiers::CONTROL | Modifiers::SHIFT;
                    if shortcut.matches(mods, Code::Space) {
                        toggle_bubble(app);
                    } else if shortcut.matches(mods, Code::Enter) {
                        match quick_action(app.clone(), "what_to_answer".into()) {
                            Ok(_) => {}
                            Err(e) => toast(app, e, "error"),
                        }
                    } else if shortcut.matches(mods, Code::KeyS) {
                        let app2 = app.clone();
                        tauri::async_runtime::spawn(async move { screenshot_answer_inner(app2).await });
                    } else if shortcut.matches(mods, Code::KeyX) {
                        toggle_click_through(app);
                    }
                })
                .build(),
        )
        .setup(|app| {
            let dir = app.path().app_data_dir()?;
            let settings: Settings = load_json(&dir.join("settings.json"));
            let profile: Profile = load_json(&dir.join("profile.json"));

            let secrets = Secrets::new(&dir);
            let mut keys = HashMap::new();
            for p in providers::PROVIDERS {
                if let Some(k) = secrets.get(p.id) {
                    keys.insert(p.id.to_string(), k);
                }
            }

            if let Some(w) = app.get_webview_window("main") {
                let _ = w.set_content_protected(settings.protect_capture);
                let _ = w.set_skip_taskbar(true);
            }

            let client = reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(8))
                .pool_idle_timeout(Duration::from_secs(300))
                .tcp_keepalive(Duration::from_secs(30))
                .build()?;

            let listen = settings.listen;
            app.manage(AppState {
                settings: Mutex::new(settings),
                profile: Mutex::new(profile),
                convo: Mutex::new(Vec::new()),
                keys: Mutex::new(keys),
                secrets,
                health: failover::Health::default(),
                answer_seq: AtomicU64::new(0),
                click_through: AtomicBool::new(false),
                collapsed: AtomicBool::new(false),
                stt: Mutex::new(None),
                stt_state: Mutex::new(("loading".into(), "Loading speech model…".into())),
                capture_stop: Mutex::new(None),
                capture_status: Mutex::new(None),
                audio_level: Arc::new(AtomicU32::new(0)),
                last_transcript: Mutex::new(String::new()),
                saved_size: Mutex::new(None),
                client,
                dir,
            });

            let handle = app.handle().clone();
            load_stt(handle.clone());
            if listen {
                start_capture(&handle);
            }

            // Keep the model lists fresh so new models appear by themselves.
            let refresher = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    refresh_all(&refresher).await;
                    tokio::time::sleep(Duration::from_secs(20 * 60)).await;
                }
            });

            // Global hotkeys; a failure (key already taken) must never stop the app.
            let mods = Modifiers::CONTROL | Modifiers::SHIFT;
            for code in [Code::Space, Code::Enter, Code::KeyS, Code::KeyX] {
                if let Err(e) = app.global_shortcut().register(Shortcut::new(Some(mods), code)) {
                    eprintln!("could not register hotkey {code:?}: {e}");
                }
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            connect_provider,
            disconnect_provider,
            select_model,
            refresh_models,
            open_key_page,
            save_profile,
            ask,
            quick_action,
            screenshot_answer,
            test_screenshot,
            cancel_answer,
            clear_conversation,
            set_listening,
            diagnostics,
            collapse,
            expand,
            set_bubble_wide,
        ])
        .run(tauri::generate_context!())
        .expect("error while running ORBITAL");
}
