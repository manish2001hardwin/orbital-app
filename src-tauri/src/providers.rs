//! Provider registry, live model discovery and model-list hygiene.
//! The user only ever sees a provider name, a "get key" button and a model list;
//! base URLs and protocols live here.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wire {
    Anthropic,
    OpenAi,
}

pub struct ProviderDef {
    pub id: &'static str,
    pub label: &'static str,
    pub wire: Wire,
    pub base_url: &'static str,
    pub key_url: &'static str,
}

/// UI order. Failover order is `FAILOVER_ORDER`.
pub const PROVIDERS: &[ProviderDef] = &[
    ProviderDef { id: "anthropic", label: "Anthropic (Claude)", wire: Wire::Anthropic, base_url: "https://api.anthropic.com", key_url: "https://platform.claude.com/settings/keys" },
    ProviderDef { id: "openai", label: "OpenAI", wire: Wire::OpenAi, base_url: "https://api.openai.com/v1", key_url: "https://platform.openai.com/api-keys" },
    ProviderDef { id: "gemini", label: "Google Gemini", wire: Wire::OpenAi, base_url: "https://generativelanguage.googleapis.com/v1beta/openai", key_url: "https://aistudio.google.com/apikey" },
    ProviderDef { id: "groq", label: "Groq", wire: Wire::OpenAi, base_url: "https://api.groq.com/openai/v1", key_url: "https://console.groq.com/keys" },
    ProviderDef { id: "cerebras", label: "Cerebras", wire: Wire::OpenAi, base_url: "https://api.cerebras.ai/v1", key_url: "https://cloud.cerebras.ai" },
    ProviderDef { id: "openrouter", label: "OpenRouter", wire: Wire::OpenAi, base_url: "https://openrouter.ai/api/v1", key_url: "https://openrouter.ai/keys" },
];

/// Fast providers first: the backup for a stalled answer should be quick.
pub const FAILOVER_ORDER: &[&str] = &["groq", "cerebras", "gemini", "openai", "anthropic", "openrouter"];

pub fn def(id: &str) -> Option<&'static ProviderDef> {
    PROVIDERS.iter().find(|p| p.id == id)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    pub label: String,
    pub vision: bool,
    pub created: i64,
}

#[derive(Debug)]
pub enum ModelsError {
    InvalidKey,
    Unreachable(String),
    Other(String),
}

impl std::fmt::Display for ModelsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelsError::InvalidKey => write!(f, "That key was not accepted."),
            ModelsError::Unreachable(e) => write!(f, "Could not reach the provider: {e}"),
            ModelsError::Other(e) => write!(f, "{e}"),
        }
    }
}

// ───────────────────────────── filtering ─────────────────────────────

const NEVER_CHAT: [&str; 17] = [
    "embed", "whisper", "tts", "audio", "realtime", "transcribe", "moderation", "dall-e", "imagen", "veo",
    "guard", "playai", "orpheus", "rerank", "aqa", "sora", "davinci",
];

pub fn is_chat_model(provider: &str, id: &str) -> bool {
    let l = id.to_lowercase();
    if NEVER_CHAT.iter().any(|b| l.contains(b)) {
        return false;
    }
    match provider {
        "openai" => {
            (l.starts_with("gpt-") || l.starts_with("chatgpt") || l.starts_with("o1") || l.starts_with("o3") || l.starts_with("o4"))
                && !l.contains("instruct")
                && !l.contains("search")
                && !l.contains("image")
                && !l.contains("codex")
        }
        "gemini" => {
            (l.contains("gemini") || l.contains("gemma")) && !l.contains("image") && !l.contains("live") && !l.contains("robotics") && !l.contains("computer-use")
        }
        _ => true,
    }
}

pub fn supports_vision(provider: &str, id: &str, extra: &Value) -> bool {
    let l = id.to_lowercase();
    match provider {
        "anthropic" => true,
        "gemini" => l.contains("gemini"),
        "openai" => {
            !l.contains("gpt-3.5")
                && (l.contains("gpt-4o") || l.contains("gpt-4.1") || l.contains("gpt-4-turbo") || l.contains("gpt-5") || l.starts_with("o1") || l.starts_with("o3") || l.starts_with("o4"))
        }
        "groq" => l.contains("llama-4") || l.contains("vision"),
        "openrouter" => extra
            .pointer("/architecture/input_modalities")
            .and_then(Value::as_array)
            .map(|a| a.iter().any(|m| m.as_str() == Some("image")))
            .unwrap_or(false),
        _ => false,
    }
}

/// Parse a provider's `/models` response into a clean, newest-first list.
pub fn parse_models(provider: &str, body: &Value) -> Vec<ModelInfo> {
    let items = body.get("data").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut out: Vec<ModelInfo> = items
        .iter()
        .filter_map(|m| {
            let raw_id = m.get("id").and_then(Value::as_str)?;
            let id = raw_id.strip_prefix("models/").unwrap_or(raw_id).to_string();
            if !is_chat_model(provider, &id) {
                return None;
            }
            let created = m
                .get("created")
                .and_then(Value::as_i64)
                .or_else(|| m.get("created_at").and_then(Value::as_str).map(rfc3339_sort_key))
                .unwrap_or(0);
            let label = m
                .get("display_name")
                .or_else(|| m.get("name"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&id)
                .to_string();
            Some(ModelInfo { vision: supports_vision(provider, &id, m), id, label, created })
        })
        .collect();
    out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
    out.dedup_by(|a, b| a.id == b.id);
    out
}

/// A sortable number from "2025-10-01T00:00:00Z" (no date library needed).
fn rfc3339_sort_key(s: &str) -> i64 {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).take(14).collect();
    digits.parse::<i64>().unwrap_or(0)
}

/// Pick a sensible fast default for a provider (used for failover targets).
pub fn auto_pick(provider: &str, models: &[ModelInfo]) -> Option<String> {
    let prefs: &[&str] = match provider {
        "anthropic" => &["haiku"],
        "openai" => &["gpt-4o-mini", "gpt-4.1-mini", "mini"],
        "gemini" => &["flash"],
        "groq" => &["llama-3.3-70b", "70b", "llama"],
        "cerebras" => &["llama", "gpt-oss", "70b"],
        "openrouter" => &["gpt-4o-mini", "claude", "gemini"],
        _ => &[],
    };
    let bad = ["lite", "preview", "thinking", "reasoning", "exp"];
    for p in prefs {
        if let Some(m) = models.iter().find(|m| {
            let l = m.id.to_lowercase();
            l.contains(p) && !bad.iter().any(|b| l.contains(b))
        }) {
            return Some(m.id.clone());
        }
    }
    models.first().map(|m| m.id.clone())
}

/// Best vision-capable model of a provider, preferring the one the user chose.
pub fn pick_vision(provider: &str, models: &[ModelInfo], preferred: Option<&str>) -> Option<String> {
    if let Some(p) = preferred {
        if models.iter().any(|m| m.id == p && m.vision) {
            return Some(p.to_string());
        }
    }
    let vision: Vec<ModelInfo> = models.iter().filter(|m| m.vision).cloned().collect();
    auto_pick(provider, &vision)
}

// ───────────────────────────── network ─────────────────────────────

pub async fn fetch_models(
    client: &reqwest::Client,
    provider: &ProviderDef,
    base_url: &str,
    key: &str,
) -> Result<Vec<ModelInfo>, ModelsError> {
    let base = base_url.trim_end_matches('/');
    let rb = match provider.wire {
        Wire::Anthropic => {
            let url = if base.ends_with("/v1") { format!("{base}/models?limit=1000") } else { format!("{base}/v1/models?limit=1000") };
            client.get(url).header("x-api-key", key).header("anthropic-version", "2023-06-01")
        }
        Wire::OpenAi => client.get(format!("{base}/models")).bearer_auth(key),
    };
    let resp = rb
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| ModelsError::Unreachable(e.to_string()))?;
    let status = resp.status();
    if status.as_u16() == 401 || status.as_u16() == 403 {
        return Err(ModelsError::InvalidKey);
    }
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        let detail: String = body.chars().take(160).collect();
        return Err(ModelsError::Other(format!("{} returned {status}: {detail}", provider.label)));
    }
    let body: Value = resp.json().await.map_err(|e| ModelsError::Other(format!("Unexpected reply: {e}")))?;
    let models = parse_models(provider.id, &body);
    if models.is_empty() {
        return Err(ModelsError::Other("The key works, but no chat models were found for it.".into()));
    }
    Ok(models)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn registry_is_consistent() {
        assert!(PROVIDERS.iter().all(|p| p.key_url.starts_with("https://") && p.base_url.starts_with("https://")));
        for id in FAILOVER_ORDER {
            assert!(def(id).is_some(), "{id}");
        }
        assert_eq!(FAILOVER_ORDER.len(), PROVIDERS.len());
    }

    #[test]
    fn openai_list_is_filtered_and_sorted() {
        let body = json!({"data":[
            {"id":"text-embedding-3-small","created":5},
            {"id":"gpt-4o-mini","created":100},
            {"id":"whisper-1","created":3},
            {"id":"gpt-4.1","created":300},
            {"id":"gpt-4o-mini-tts","created":4},
            {"id":"o3-mini","created":200},
            {"id":"gpt-3.5-turbo-instruct","created":1},
            {"id":"dall-e-3","created":2},
            {"id":"gpt-image-1","created":2}
        ]});
        let m = parse_models("openai", &body);
        let ids: Vec<&str> = m.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["gpt-4.1", "o3-mini", "gpt-4o-mini"]);
        assert!(m.iter().all(|x| x.vision));
    }

    #[test]
    fn gemini_prefix_is_stripped() {
        let body = json!({"data":[
            {"id":"models/gemini-2.5-flash"},
            {"id":"models/text-embedding-004"},
            {"id":"models/gemini-2.5-flash-image"},
            {"id":"models/gemini-2.5-pro"}
        ]});
        let m = parse_models("gemini", &body);
        let ids: Vec<&str> = m.iter().map(|x| x.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-2.5-pro", "gemini-2.5-flash"]);
    }

    #[test]
    fn anthropic_uses_display_name_and_date() {
        let body = json!({"data":[
            {"id":"claude-haiku-5-5","display_name":"Claude Haiku 5.5","created_at":"2026-06-01T00:00:00Z"},
            {"id":"claude-sonnet-5-5","display_name":"Claude Sonnet 5.5","created_at":"2026-07-01T00:00:00Z"}
        ]});
        let m = parse_models("anthropic", &body);
        assert_eq!(m[0].id, "claude-sonnet-5-5");
        assert_eq!(m[0].label, "Claude Sonnet 5.5");
        assert!(m[0].vision);
    }

    #[test]
    fn groq_drops_audio_models_and_flags_vision() {
        let body = json!({"data":[
            {"id":"whisper-large-v3-turbo","created":9},
            {"id":"llama-3.3-70b-versatile","created":5},
            {"id":"meta-llama/llama-4-scout-17b-16e-instruct","created":8},
            {"id":"meta-llama/llama-guard-4-12b","created":7}
        ]});
        let m = parse_models("groq", &body);
        assert_eq!(m.len(), 2);
        assert!(m.iter().find(|x| x.id.contains("llama-4")).unwrap().vision);
        assert!(!m.iter().find(|x| x.id.contains("3.3")).unwrap().vision);
    }

    #[test]
    fn openrouter_reads_modalities() {
        let body = json!({"data":[
            {"id":"openai/gpt-4o-mini","name":"GPT-4o mini","created":10,"architecture":{"input_modalities":["text","image"]}},
            {"id":"meta-llama/llama-3.1-8b","name":"Llama","created":9,"architecture":{"input_modalities":["text"]}}
        ]});
        let m = parse_models("openrouter", &body);
        assert!(m[0].vision && !m[1].vision);
    }

    #[test]
    fn auto_pick_prefers_fast_models() {
        let mk = |ids: &[&str]| -> Vec<ModelInfo> {
            ids.iter().map(|i| ModelInfo { id: i.to_string(), label: i.to_string(), vision: true, created: 0 }).collect()
        };
        assert_eq!(auto_pick("anthropic", &mk(&["claude-opus-5-5", "claude-haiku-5-5"])).as_deref(), Some("claude-haiku-5-5"));
        assert_eq!(auto_pick("openai", &mk(&["gpt-4.1", "gpt-4o-mini"])).as_deref(), Some("gpt-4o-mini"));
        assert_eq!(auto_pick("gemini", &mk(&["gemini-2.5-pro", "gemini-2.5-flash-lite", "gemini-2.5-flash"])).as_deref(), Some("gemini-2.5-flash"));
        assert_eq!(auto_pick("groq", &mk(&["qwen3-32b", "llama-3.3-70b-versatile"])).as_deref(), Some("llama-3.3-70b-versatile"));
        assert_eq!(auto_pick("groq", &mk(&["qwen3-32b"])).as_deref(), Some("qwen3-32b"));
        assert_eq!(auto_pick("groq", &[]), None);
    }

    #[test]
    fn pick_vision_respects_choice() {
        let m = vec![
            ModelInfo { id: "a".into(), label: "a".into(), vision: false, created: 0 },
            ModelInfo { id: "b-flash".into(), label: "b".into(), vision: true, created: 0 },
            ModelInfo { id: "c".into(), label: "c".into(), vision: true, created: 0 },
        ];
        assert_eq!(pick_vision("gemini", &m, Some("c")).as_deref(), Some("c"));
        assert_eq!(pick_vision("gemini", &m, Some("a")).as_deref(), Some("b-flash"));
        assert_eq!(pick_vision("groq", &m[..1], None), None);
    }
}
