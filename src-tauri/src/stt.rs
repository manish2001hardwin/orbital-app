//! Local speech-to-text: NVIDIA Parakeet (110M, int8, NeMo CTC) run by sherpa-onnx.
//! Runs fully offline on the CPU, so there are no request limits and no outages.
//! The recognizer lives on its own thread; callers send audio and await the text.

use crate::sherpa_ffi as ffi;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

pub const MODEL_FILE: &str = "model.int8.onnx";
pub const TOKENS_FILE: &str = "tokens.txt";

struct Recognizer {
    api: ffi::Api,
    ptr: *const ffi::OfflineRecognizer,
}

impl Recognizer {
    fn new(api: ffi::Api, dir: &Path, threads: i32) -> Result<Self, String> {
        let model = CString::new(dir.join(MODEL_FILE).to_string_lossy().to_string()).map_err(|e| e.to_string())?;
        let tokens = CString::new(dir.join(TOKENS_FILE).to_string_lossy().to_string()).map_err(|e| e.to_string())?;
        let provider = CString::new("cpu").map_err(|e| e.to_string())?;
        let method = CString::new("greedy_search").map_err(|e| e.to_string())?;
        // SAFETY: an all-zero config means "defaults / NULL" for sherpa-onnx; the CStrings above
        // stay alive until creation returns, and the struct layout is asserted in sherpa_ffi.
        let ptr = unsafe {
            let mut mc: ffi::OfflineModelConfig = std::mem::zeroed();
            mc.num_threads = threads;
            mc.provider = provider.as_ptr();
            mc.tokens = tokens.as_ptr();
            mc.nemo_ctc.model = model.as_ptr();
            let mut rc: ffi::OfflineRecognizerConfig = std::mem::zeroed();
            rc.model_config = mc;
            rc.decoding_method = method.as_ptr();
            (api.create_recognizer)(&rc)
        };
        if ptr.is_null() {
            return Err("The speech model could not be loaded.".into());
        }
        Ok(Self { api, ptr })
    }

    fn decode(&self, samples_16k: &[f32]) -> String {
        if samples_16k.is_empty() {
            return String::new();
        }
        let a = &self.api;
        // SAFETY: the stream and result are created and destroyed inside this call.
        unsafe {
            let stream = (a.create_stream)(self.ptr);
            (a.accept_waveform)(stream, 16_000, samples_16k.as_ptr(), samples_16k.len() as i32);
            (a.decode_stream)(self.ptr, stream);
            let res = (a.get_result)(stream);
            let text = if res.is_null() || (*res).text.is_null() {
                String::new()
            } else {
                CStr::from_ptr((*res).text).to_string_lossy().trim().to_string()
            };
            if !res.is_null() {
                (a.destroy_result)(res);
            }
            (a.destroy_stream)(stream);
            text
        }
    }
}

impl Drop for Recognizer {
    fn drop(&mut self) {
        // SAFETY: ptr came from create_recognizer and is destroyed exactly once.
        unsafe { (self.api.destroy_recognizer)(self.ptr) };
    }
}

struct Job {
    samples: Vec<f32>,
    reply: tokio::sync::oneshot::Sender<String>,
}

pub struct Stt {
    tx: mpsc::Sender<Job>,
}

/// True if `dir` holds the model files.
pub fn is_model_dir(dir: &Path) -> bool {
    dir.join(MODEL_FILE).is_file() && dir.join(TOKENS_FILE).is_file()
}

/// First existing model directory among the candidates.
pub fn find_model_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| is_model_dir(p)).cloned()
}

impl Stt {
    /// Load the model (about a second) and start the worker thread.
    pub fn start(dir: PathBuf, lib_dirs: Vec<PathBuf>) -> Result<Stt, String> {
        if !is_model_dir(&dir) {
            return Err(format!("Speech model files not found in {}", dir.display()));
        }
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2).clamp(1, 2) as i32;
        let (tx, rx) = mpsc::channel::<Job>();
        let (init_tx, init_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("orbital-stt".into())
            .spawn(move || match ffi::Api::load(&lib_dirs).and_then(|api| Recognizer::new(api, &dir, threads)) {
                Ok(rec) => {
                    let _ = init_tx.send(Ok(()));
                    for job in rx {
                        let _ = job.reply.send(rec.decode(&job.samples));
                    }
                }
                Err(e) => {
                    let _ = init_tx.send(Err(e));
                }
            })
            .map_err(|e| e.to_string())?;
        init_rx.recv().map_err(|_| "The speech engine stopped unexpectedly.".to_string())??;
        Ok(Stt { tx })
    }

    pub async fn transcribe(&self, samples_16k: Vec<f32>) -> Result<String, String> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx.send(Job { samples: samples_16k, reply }).map_err(|_| "The speech engine is not running.".to_string())?;
        rx.await.map_err(|_| "The speech engine stopped.".to_string())
    }

    /// For the installer self-test (no async runtime there).
    pub fn transcribe_blocking(&self, samples_16k: Vec<f32>) -> Result<String, String> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.tx.send(Job { samples: samples_16k, reply }).map_err(|_| "The speech engine is not running.".to_string())?;
        rx.blocking_recv().map_err(|_| "The speech engine stopped.".to_string())
    }
}

/// Read a 16-bit mono/stereo WAV into mono f32 (used by the self-test and tests).
pub fn read_wav_mono_f32(path: &Path) -> Result<(Vec<f32>, u32), String> {
    let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels.max(1) as usize;
    let raw: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Int => r.samples::<i16>().map(|s| s.map(|v| v as f32 / 32768.0)).collect::<Result<_, _>>().map_err(|e| e.to_string())?,
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>().map_err(|e| e.to_string())?,
    };
    let mono = raw.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect();
    Ok((mono, spec.sample_rate))
}

/// Short fillers and empty results are not worth showing or answering.
pub fn is_noise_transcript(text: &str) -> bool {
    let t: String = text.trim().trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase();
    if t.chars().count() < 2 {
        return true;
    }
    const FILLERS: [&str; 8] = ["uh", "um", "hmm", "mm", "mhm", "uh huh", "ah", "huh"];
    FILLERS.contains(&t.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_fillers() {
        assert!(is_noise_transcript(" Um. "));
        assert!(is_noise_transcript("."));
        assert!(is_noise_transcript(""));
        assert!(!is_noise_transcript("What is a mutex?"));
        assert!(!is_noise_transcript("Okay, tell me about yourself."));
    }

    #[test]
    fn model_dir_detection() {
        let d = std::env::temp_dir().join(format!("orbital-model-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(!is_model_dir(&d));
        std::fs::write(d.join(MODEL_FILE), b"x").unwrap();
        std::fs::write(d.join(TOKENS_FILE), b"x").unwrap();
        assert!(is_model_dir(&d));
        assert_eq!(find_model_dir(&[PathBuf::from("/nope"), d.clone()]), Some(d.clone()));
        let _ = std::fs::remove_dir_all(d);
    }

    /// Real end-to-end decode. Runs when the model is present (CI downloads it).
    #[test]
    fn decodes_real_speech_when_model_present() {
        let Some(dir) = std::env::var_os("ORBITAL_STT_MODEL").map(PathBuf::from).filter(|d| is_model_dir(d)) else {
            eprintln!("skipped: set ORBITAL_STT_MODEL to run");
            return;
        };
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("selftest").join("speech.wav");
        let (samples, rate) = read_wav_mono_f32(&wav).unwrap();
        let samples = crate::audio::StreamResampler::new(rate).process(&samples);
        let stt = Stt::start(dir, crate::sherpa_lib_dirs(None)).unwrap();
        let t = std::time::Instant::now();
        let text = stt.transcribe_blocking(samples).unwrap().to_lowercase();
        eprintln!("decoded in {:?}: {text}", t.elapsed());
        assert!(text.contains("portrait") && text.contains("phoebe"), "unexpected transcript: {text}");
    }
}
