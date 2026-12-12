//! API-key storage. Windows Credential Manager when available; otherwise (or if the
//! credential store refuses) a small JSON file in the app data folder.

use std::collections::BTreeMap;
use std::path::PathBuf;

const SERVICE: &str = "ORBITAL";

pub struct Secrets {
    file: PathBuf,
}

#[cfg(windows)]
fn os_get(id: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, id).ok()?.get_password().ok()
}
#[cfg(windows)]
fn os_set(id: &str, key: &str) -> bool {
    keyring::Entry::new(SERVICE, id)
        .and_then(|e| e.set_password(key))
        .is_ok()
}
#[cfg(windows)]
fn os_delete(id: &str) {
    if let Ok(e) = keyring::Entry::new(SERVICE, id) {
        let _ = e.delete_credential();
    }
}

#[cfg(not(windows))]
fn os_get(_id: &str) -> Option<String> {
    let _ = SERVICE;
    None
}
#[cfg(not(windows))]
fn os_set(_id: &str, _key: &str) -> bool {
    false
}
#[cfg(not(windows))]
fn os_delete(_id: &str) {}

impl Secrets {
    pub fn new(dir: &std::path::Path) -> Self {
        Self { file: dir.join("secrets.json") }
    }

    fn read_file(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(&self.file)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write_file(&self, map: &BTreeMap<String, String>) {
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if map.is_empty() {
            let _ = std::fs::remove_file(&self.file);
            return;
        }
        if let Ok(json) = serde_json::to_vec(map) {
            let tmp = self.file.with_extension("json.tmp");
            if std::fs::write(&tmp, json).is_ok() {
                let _ = std::fs::rename(&tmp, &self.file);
            }
        }
    }

    pub fn get(&self, id: &str) -> Option<String> {
        os_get(id).or_else(|| self.read_file().get(id).cloned()).filter(|k| !k.is_empty())
    }

    pub fn set(&self, id: &str, key: &str) {
        let mut map = self.read_file();
        if os_set(id, key) {
            map.remove(id);
        } else {
            map.insert(id.to_string(), key.to_string());
        }
        self.write_file(&map);
    }

    pub fn delete(&self, id: &str) {
        os_delete(id);
        let mut map = self.read_file();
        map.remove(id);
        self.write_file(&map);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_delete_round_trip() {
        let dir = std::env::temp_dir().join(format!("orbital-secrets-{}", std::process::id()));
        let s = Secrets::new(&dir);
        assert!(s.get("openai").is_none());
        s.set("openai", "sk-test-123");
        s.set("groq", "gsk-abc");
        assert_eq!(s.get("openai").as_deref(), Some("sk-test-123"));
        s.set("openai", "sk-new");
        assert_eq!(s.get("openai").as_deref(), Some("sk-new"));
        s.delete("openai");
        assert!(s.get("openai").is_none());
        assert_eq!(s.get("groq").as_deref(), Some("gsk-abc"));
        s.delete("groq");
        assert!(!dir.join("secrets.json").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
