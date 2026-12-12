//! Persistent settings and the candidate profile (resume + job description).
//! Small JSON files in the app data directory. API keys live in `secrets.rs`.

use crate::providers::ModelInfo;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The model used first for every answer: (provider id, model id).
    pub active_provider: String,
    pub active_model: String,
    /// The model chosen for each provider (used when that provider is a failover target).
    pub chosen: BTreeMap<String, String>,
    /// Last known model list per provider, so the dropdown is instant at startup.
    pub model_cache: BTreeMap<String, Vec<ModelInfo>>,
    /// Behaviour switches. Not shown in the UI: ORBITAL always auto-answers and hides itself.
    pub auto_answer: bool,
    pub protect_capture: bool,
    pub listen: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active_provider: String::new(),
            active_model: String::new(),
            chosen: BTreeMap::new(),
            model_cache: BTreeMap::new(),
            auto_answer: true,
            protect_capture: true,
            listen: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub resume_text: String,
    pub jd_text: String,
    pub company: String,
    pub role: String,
    pub notes: String,
}

pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

/// Write via a temp file + rename so a crash can never leave half a file behind.
pub fn save_json<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_always_on() {
        let s = Settings::default();
        assert!(s.auto_answer && s.protect_capture && s.listen);
    }

    #[test]
    fn old_settings_files_still_load() {
        // v0.1 files had other fields; unknown ones are ignored, missing ones default.
        let s: Settings = serde_json::from_str(r#"{"provider":"anthropic","api_key":"x","model":"m"}"#).unwrap();
        assert!(s.active_provider.is_empty());
        assert!(s.auto_answer);
    }

    #[test]
    fn json_round_trip_on_disk() {
        let dir = std::env::temp_dir().join(format!("orbital-test-{}", std::process::id()));
        let path = dir.join("profile.json");
        let p = Profile { resume_text: "R".into(), jd_text: "J".into(), ..Default::default() };
        save_json(&path, &p).unwrap();
        let back: Profile = load_json(&path);
        assert_eq!(back.resume_text, "R");
        assert_eq!(back.jd_text, "J");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_yields_default() {
        let dir = std::env::temp_dir().join(format!("orbital-test-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, "{not json").unwrap();
        let s: Settings = load_json(&path);
        assert!(s.listen);
        let _ = fs::remove_dir_all(dir);
    }
}
