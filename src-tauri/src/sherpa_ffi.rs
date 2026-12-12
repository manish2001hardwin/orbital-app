//! Minimal runtime binding to sherpa-onnx's C API (v1.12.9).
//!
//! The C structs below are copied from the library's own header (via generated bindings),
//! so no bindgen, cmake or build-time download is needed. The shared library is loaded at
//! runtime with `libloading`; layout is checked by the compile-time asserts at the bottom.
#![allow(non_snake_case, dead_code)]

use libloading::Library;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FeatureConfig {
    pub sample_rate: i32,
    pub feature_dim: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TransducerModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub joiner: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SingleModelConfig {
    pub model: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct WhisperModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub language: *const c_char,
    pub task: *const c_char,
    pub tail_paddings: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct SenseVoiceModelConfig {
    pub model: *const c_char,
    pub language: *const c_char,
    pub use_itn: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MoonshineModelConfig {
    pub preprocessor: *const c_char,
    pub encoder: *const c_char,
    pub uncached_decoder: *const c_char,
    pub cached_decoder: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FireRedAsrModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CanaryModelConfig {
    pub encoder: *const c_char,
    pub decoder: *const c_char,
    pub src_lang: *const c_char,
    pub tgt_lang: *const c_char,
    pub use_pnc: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineModelConfig {
    pub transducer: TransducerModelConfig,
    pub paraformer: SingleModelConfig,
    pub nemo_ctc: SingleModelConfig,
    pub whisper: WhisperModelConfig,
    pub tdnn: SingleModelConfig,
    pub tokens: *const c_char,
    pub num_threads: i32,
    pub debug: i32,
    pub provider: *const c_char,
    pub model_type: *const c_char,
    pub modeling_unit: *const c_char,
    pub bpe_vocab: *const c_char,
    pub telespeech_ctc: *const c_char,
    pub sense_voice: SenseVoiceModelConfig,
    pub moonshine: MoonshineModelConfig,
    pub fire_red_asr: FireRedAsrModelConfig,
    pub dolphin: SingleModelConfig,
    pub zipformer_ctc: SingleModelConfig,
    pub canary: CanaryModelConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct LmConfig {
    pub model: *const c_char,
    pub scale: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomophoneReplacerConfig {
    pub dict_dir: *const c_char,
    pub lexicon: *const c_char,
    pub rule_fsts: *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineRecognizerConfig {
    pub feat_config: FeatureConfig,
    pub model_config: OfflineModelConfig,
    pub lm_config: LmConfig,
    pub decoding_method: *const c_char,
    pub max_active_paths: i32,
    pub hotwords_file: *const c_char,
    pub hotwords_score: f32,
    pub rule_fsts: *const c_char,
    pub rule_fars: *const c_char,
    pub blank_penalty: f32,
    pub hr: HomophoneReplacerConfig,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct OfflineRecognizerResult {
    pub text: *const c_char,
    pub timestamps: *mut f32,
    pub count: i32,
    pub tokens: *const c_char,
    pub tokens_arr: *const *const c_char,
    pub json: *const c_char,
    pub lang: *const c_char,
    pub emotion: *const c_char,
    pub event: *const c_char,
}

#[repr(C)]
pub struct OfflineRecognizer {
    _private: [u8; 0],
}
#[repr(C)]
pub struct OfflineStream {
    _private: [u8; 0],
}

// The C layout the library was compiled with (64-bit): a mismatch here would crash at runtime,
// so refuse to compile instead.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<OfflineModelConfig>() == 272);
    assert!(std::mem::size_of::<OfflineRecognizerConfig>() == 376);
    assert!(std::mem::size_of::<OfflineRecognizerResult>() == 72);
};

type CreateRecognizer = unsafe extern "C" fn(*const OfflineRecognizerConfig) -> *const OfflineRecognizer;
type DestroyRecognizer = unsafe extern "C" fn(*const OfflineRecognizer);
type CreateStream = unsafe extern "C" fn(*const OfflineRecognizer) -> *const OfflineStream;
type DestroyStream = unsafe extern "C" fn(*const OfflineStream);
type AcceptWaveform = unsafe extern "C" fn(*const OfflineStream, i32, *const f32, i32);
type DecodeStream = unsafe extern "C" fn(*const OfflineRecognizer, *const OfflineStream);
type GetResult = unsafe extern "C" fn(*const OfflineStream) -> *const OfflineRecognizerResult;
type DestroyResult = unsafe extern "C" fn(*const OfflineRecognizerResult);

/// Loaded library + the functions ORBITAL uses.
pub struct Api {
    pub create_recognizer: CreateRecognizer,
    pub destroy_recognizer: DestroyRecognizer,
    pub create_stream: CreateStream,
    pub destroy_stream: DestroyStream,
    pub accept_waveform: AcceptWaveform,
    pub decode_stream: DecodeStream,
    pub get_result: GetResult,
    pub destroy_result: DestroyResult,
    // Keep the libraries mapped for as long as the function pointers are used.
    _libs: Vec<Library>,
}

#[cfg(windows)]
const C_API: &str = "sherpa-onnx-c-api.dll";
#[cfg(windows)]
const DEPS: [&str; 3] = ["cargs.dll", "onnxruntime_providers_shared.dll", "onnxruntime.dll"];

#[cfg(target_os = "macos")]
const C_API: &str = "libsherpa-onnx-c-api.dylib";
#[cfg(target_os = "macos")]
const DEPS: [&str; 1] = ["libonnxruntime.dylib"];

#[cfg(all(not(windows), not(target_os = "macos")))]
const C_API: &str = "libsherpa-onnx-c-api.so";
#[cfg(all(not(windows), not(target_os = "macos")))]
const DEPS: [&str; 1] = ["libonnxruntime.so"];

impl Api {
    /// Find the library in `dirs` (or on the system search path) and bind the functions.
    pub fn load(dirs: &[PathBuf]) -> Result<Api, String> {
        let mut tried = Vec::new();
        for dir in dirs {
            let c_api = dir.join(C_API);
            if c_api.is_file() {
                return Self::load_from(dir, &c_api);
            }
            tried.push(dir.display().to_string());
        }
        // Last resort: let the OS find it.
        match unsafe { Library::new(C_API) } {
            Ok(lib) => Self::bind(vec![lib]),
            Err(e) => Err(format!("Speech engine library ({C_API}) not found ({e}); looked in: {}", tried.join(", "))),
        }
    }

    fn load_from(dir: &Path, c_api: &Path) -> Result<Api, String> {
        let mut libs = Vec::new();
        // Load the dependencies by absolute path first. Windows then reuses an already loaded
        // module of the same name when the main library imports it, so it does not matter
        // whether the install directory is on the DLL search path.
        for dep in DEPS {
            let p = dir.join(dep);
            if p.is_file() {
                libs.push(unsafe { Library::new(&p) }.map_err(|e| format!("Could not load {}: {e}", p.display()))?);
            }
        }
        libs.push(unsafe { Library::new(c_api) }.map_err(|e| format!("Could not load {}: {e}", c_api.display()))?);
        Self::bind(libs)
    }

    fn bind(libs: Vec<Library>) -> Result<Api, String> {
        let main = libs.last().ok_or("no library")?;
        macro_rules! sym {
            ($name:literal) => {
                *unsafe { main.get(concat!($name, "\0").as_bytes()) }
                    .map_err(|e| format!("Missing function {} in the speech engine: {e}", $name))?
            };
        }
        let create_recognizer = sym!("SherpaOnnxCreateOfflineRecognizer");
        let destroy_recognizer = sym!("SherpaOnnxDestroyOfflineRecognizer");
        let create_stream = sym!("SherpaOnnxCreateOfflineStream");
        let destroy_stream = sym!("SherpaOnnxDestroyOfflineStream");
        let accept_waveform = sym!("SherpaOnnxAcceptWaveformOffline");
        let decode_stream = sym!("SherpaOnnxDecodeOfflineStream");
        let get_result = sym!("SherpaOnnxGetOfflineStreamResult");
        let destroy_result = sym!("SherpaOnnxDestroyOfflineRecognizerResult");
        Ok(Api {
            create_recognizer,
            destroy_recognizer,
            create_stream,
            destroy_stream,
            accept_waveform,
            decode_stream,
            get_result,
            destroy_result,
            _libs: libs,
        })
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        // Never unload the speech engine: onnxruntime keeps worker threads and unloading it
        // (e.g. while the process exits) can crash. The OS reclaims it at exit.
        for lib in self._libs.drain(..) {
            std::mem::forget(lib);
        }
    }
}
