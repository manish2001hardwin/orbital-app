import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api, AppState, Profile, ProviderInfo, ShotTest } from "../lib/api";
import { readDocument } from "../lib/parse";

type Tab = "profile" | "keys" | "check";

interface Props {
  state: AppState;
  onProfileSaved: (p: Profile) => void;
  onClose: () => void;
}

// ───────────── resume / JD ─────────────

function DocCard({ title, hint, value, onChange }: { title: string; hint: string; value: string; onChange: (v: string) => void }) {
  const fileRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const [fileName, setFileName] = useState("");
  const [editing, setEditing] = useState(false);

  const onFile = async (f: File | undefined) => {
    if (!f) return;
    setBusy(true);
    setErr("");
    try {
      onChange(await readDocument(f));
      setFileName(f.name);
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
      if (fileRef.current) fileRef.current.value = "";
    }
  };

  const has = value.trim().length > 0;
  return (
    <div className={has ? "doc-card has" : "doc-card"}>
      <div className="doc-title">{title}</div>
      <div className="doc-status">
        {has ? `✓ ${fileName ? fileName + " · " : ""}${value.trim().length.toLocaleString()} characters ready` : hint}
      </div>
      <div className="doc-actions">
        <button type="button" className="btn primary" onClick={() => fileRef.current?.click()} disabled={busy}>
          {busy ? "Reading…" : has ? "Replace file" : "Upload file"}
        </button>
        <button type="button" className="btn ghost" onClick={() => setEditing((e) => !e)}>
          {editing ? "Hide text" : has ? "Edit text" : "Paste text"}
        </button>
        <input ref={fileRef} type="file" hidden accept=".pdf,.docx,.txt,.md" onChange={(e) => onFile(e.target.files?.[0])} />
      </div>
      <div className="doc-formats">PDF, DOCX, TXT or MD</div>
      {editing && <textarea rows={8} value={value} onChange={(e) => onChange(e.target.value)} placeholder={`Paste the ${title.toLowerCase()} text here…`} spellCheck={false} />}
      {err && <div className="field-error">{err}</div>}
    </div>
  );
}

function ProfileTab({ profile, onChange }: { profile: Profile; onChange: (p: Profile) => void }) {
  const set = <K extends keyof Profile>(k: K, v: Profile[K]) => onChange({ ...profile, [k]: v });
  return (
    <>
      <p className="lead">Answers are written from your resume and the job description. ORBITAL never invents experience that is not in your resume.</p>
      <div className="doc-grid">
        <DocCard title="Resume" hint="No resume yet" value={profile.resume_text} onChange={(v) => set("resume_text", v)} />
        <DocCard title="Job description" hint="No job description yet" value={profile.jd_text} onChange={(v) => set("jd_text", v)} />
      </div>
      <div className="grid2">
        <label className="field">
          <span className="field-label">Company</span>
          <input value={profile.company} onChange={(e) => set("company", e.target.value)} placeholder="e.g. Globex" />
        </label>
        <label className="field">
          <span className="field-label">Role</span>
          <input value={profile.role} onChange={(e) => set("role", e.target.value)} placeholder="e.g. Backend Engineer" />
        </label>
      </div>
      <label className="field">
        <span className="field-label">Notes (optional)</span>
        <textarea rows={3} value={profile.notes} onChange={(e) => set("notes", e.target.value)} placeholder="Talking points, things to avoid…" />
      </label>
    </>
  );
}

// ───────────── API keys ─────────────

function ProviderRow({ p, activeProvider, activeModel }: { p: ProviderInfo; activeProvider: string; activeModel: string }) {
  const [key, setKey] = useState("");
  const [status, setStatus] = useState<"idle" | "checking" | "error">("idle");
  const [message, setMessage] = useState("");
  const timer = useRef<ReturnType<typeof setTimeout>>();

  const connect = useCallback(
    async (value: string) => {
      setStatus("checking");
      setMessage("");
      try {
        await api.connectProvider(p.id, value);
        setKey("");
        setStatus("idle");
      } catch (e) {
        setStatus("error");
        setMessage(String(e));
      }
    },
    [p.id],
  );

  const onPaste = (value: string) => {
    setKey(value);
    clearTimeout(timer.current);
    const v = value.trim();
    if (v.length >= 16) timer.current = setTimeout(() => connect(v), 450);
  };

  useEffect(() => () => clearTimeout(timer.current), []);

  const current = p.id === activeProvider ? activeModel : p.chosen ?? "";
  return (
    <div className={p.connected ? "prov connected" : "prov"}>
      <div className="prov-head">
        <span className="prov-name">{p.label}</span>
        {p.connected && <span className="badge ok">Connected</span>}
        <span className="spacer" />
        <button type="button" className="btn ghost small" onClick={() => api.openKeyPage(p.id)}>
          Get key ↗
        </button>
      </div>
      {!p.connected ? (
        <>
          <input
            type="password"
            className="key-input"
            value={key}
            onChange={(e) => onPaste(e.target.value)}
            placeholder="Paste your API key"
            spellCheck={false}
            autoComplete="off"
          />
          {status === "checking" && <div className="field-hint">Checking key…</div>}
          {status === "error" && <div className="field-error">{message}</div>}
        </>
      ) : (
        <div className="prov-model">
          <select value={current} onChange={(e) => api.selectModel(p.id, e.target.value)} aria-label={`${p.label} model`}>
            {!p.models.some((m) => m.id === current) && <option value={current}>{current || "Choose a model"}</option>}
            {p.models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.label}
                {m.vision ? "  · reads images" : ""}
              </option>
            ))}
          </select>
          <button type="button" className="btn ghost small" onClick={() => api.disconnectProvider(p.id)}>
            Remove
          </button>
        </div>
      )}
    </div>
  );
}

function KeysTab({ state }: { state: AppState }) {
  return (
    <>
      <p className="lead">
        Paste a key and your models appear. Pick one and you are ready. Connect more than one provider and ORBITAL switches by itself if one runs out of limit.
      </p>
      <div className="prov-list">
        {state.providers.map((p) => (
          <ProviderRow key={p.id} p={p} activeProvider={state.active_provider} activeModel={state.active_model} />
        ))}
      </div>
    </>
  );
}

// ───────────── check ─────────────

function CheckTab({ state }: { state: AppState }) {
  const [level, setLevel] = useState(0);
  const [heard, setHeard] = useState("");
  const [shot, setShot] = useState<ShotTest | null>(null);
  const [shotErr, setShotErr] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const d = await api.diagnostics();
        if (alive) {
          setLevel(d.level);
          setHeard(d.last_transcript);
        }
      } catch {
        /* backend not ready */
      }
    };
    tick();
    const id = setInterval(tick, 300);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, []);

  const runShot = async () => {
    setBusy(true);
    setShotErr("");
    try {
      setShot(await api.testScreenshot());
    } catch (e) {
      setShotErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const pct = Math.min(100, Math.round(Math.sqrt(level) * 220));
  const sttText = state.stt_state === "ready" ? "Ready" : state.stt_state === "loading" ? "Loading…" : state.stt_message || "Error";
  return (
    <>
      <p className="lead">Quick checks before an interview. Play any video with speech and watch the meter move.</p>
      <div className="check-card">
        <div className="check-row">
          <span>Interviewer audio</span>
          <span className={state.device ? "ok" : "bad"}>{state.device ?? state.capture_error ?? "Starting…"}</span>
        </div>
        <div className="meter" aria-label="audio level">
          <div className="meter-fill" style={{ width: `${pct}%` }} />
        </div>
        <div className="check-row">
          <span>Speech engine (offline)</span>
          <span className={state.stt_state === "ready" ? "ok" : state.stt_state === "error" ? "bad" : ""}>{sttText}</span>
        </div>
        <div className="check-row">
          <span>Last heard</span>
          <span className="heard">{heard || "—"}</span>
        </div>
      </div>
      <div className="check-card">
        <div className="check-row">
          <span>Screenshot</span>
          <button className="btn primary small" onClick={runShot} disabled={busy}>
            {busy ? "Capturing…" : "Test screenshot"}
          </button>
        </div>
        {shot && (
          <div className="shot-result">
            <img src={`data:image/jpeg;base64,${shot.preview_b64}`} alt="Screenshot preview" />
            <div>
              {shot.width}×{shot.height} · {shot.kb} KB · {shot.millis} ms
              <div className="field-hint">ORBITAL itself should not appear in this picture.</div>
            </div>
          </div>
        )}
        {shotErr && <div className="field-error">{shotErr}</div>}
      </div>
    </>
  );
}

// ───────────── modal ─────────────

export default function Setup({ state, onProfileSaved, onClose }: Props) {
  const [tab, setTab] = useState<Tab>(state.providers.some((p) => p.connected) ? "profile" : "keys");
  const [profile, setProfile] = useState<Profile>(state.profile);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [live, setLive] = useState<AppState>(state);

  // Provider rows must reflect connects/selections immediately.
  useEffect(() => {
    let un: (() => void) | undefined;
    const refresh = () => api.getState().then(setLive).catch(() => {});
    listen("state-changed", refresh).then((u) => (un = u));
    return () => un?.();
  }, []);

  const save = async () => {
    setSaving(true);
    setError("");
    try {
      await api.saveProfile(profile);
      onProfileSaved(profile);
      onClose();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const tabs: [Tab, string][] = [
    ["profile", "Resume & JD"],
    ["keys", "AI keys"],
    ["check", "Check"],
  ];

  return (
    <div className="setup-backdrop">
      <div className="setup">
        <div className="setup-head" data-tauri-drag-region>
          <strong data-tauri-drag-region>Setup</strong>
          <button className="icon-btn" onClick={onClose} aria-label="Close setup">
            ×
          </button>
        </div>
        <div className="tabs">
          {tabs.map(([id, name]) => (
            <button key={id} className={tab === id ? "tab active" : "tab"} onClick={() => setTab(id)}>
              {name}
            </button>
          ))}
        </div>
        <div className="setup-body">
          {tab === "profile" && <ProfileTab profile={profile} onChange={setProfile} />}
          {tab === "keys" && <KeysTab state={live} />}
          {tab === "check" && <CheckTab state={live} />}
        </div>
        <div className="setup-foot">
          {error && <span className="field-error">{error}</span>}
          <button className="btn ghost" onClick={onClose}>
            Cancel
          </button>
          <button className="btn primary" onClick={save} disabled={saving}>
            {saving ? "Saving…" : "Save"}
          </button>
        </div>
      </div>
    </div>
  );
}
