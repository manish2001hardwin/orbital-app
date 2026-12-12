//! Streaming chat for Anthropic and any OpenAI-compatible API, with optional
//! screenshot input and precise error reporting (the failover engine needs it).

use crate::providers::Wire;
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct LlmConfig {
    pub wire: Wire,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

#[derive(Debug, Clone, Default)]
pub struct UserMessage {
    pub text: String,
    /// Base64-encoded JPEG of the screen, when answering from a screenshot.
    pub image_jpeg_b64: Option<String>,
}

#[derive(Debug)]
pub enum LlmError {
    Http { status: u16, body: String, retry_after: Option<u64> },
    Network(String),
    /// No first token (or a stalled stream) within the allowed time.
    Timeout,
    Provider(String),
    Empty,
}

impl std::fmt::Display for LlmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LlmError::Http { status, body, .. } => {
                let detail: String = body.chars().take(200).collect();
                write!(f, "HTTP {status}: {detail}")
            }
            LlmError::Network(e) => write!(f, "network error: {e}"),
            LlmError::Timeout => write!(f, "no response in time"),
            LlmError::Provider(m) => write!(f, "{m}"),
            LlmError::Empty => write!(f, "empty reply"),
        }
    }
}

/// Incremental Server-Sent-Events reader: feed raw bytes, get complete `data:` payloads.
#[derive(Default)]
pub struct SseReader {
    buf: Vec<u8>,
}

impl SseReader {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(rest) = line.strip_prefix("data:") {
                out.push(rest.trim_start().to_string());
            }
        }
        out
    }
}

pub enum Delta {
    Text(String),
    Done,
    Error(String),
    Ignore,
}

pub fn parse_anthropic(payload: &str) -> Delta {
    let Ok(v) = serde_json::from_str::<Value>(payload) else { return Delta::Ignore };
    match v.get("type").and_then(Value::as_str) {
        Some("content_block_delta") => v
            .pointer("/delta/text")
            .and_then(Value::as_str)
            .map(|t| Delta::Text(t.to_string()))
            .unwrap_or(Delta::Ignore),
        Some("message_stop") => Delta::Done,
        Some("error") => Delta::Error(v.pointer("/error/message").and_then(Value::as_str).unwrap_or("provider error").to_string()),
        _ => Delta::Ignore,
    }
}

pub fn parse_openai(payload: &str) -> Delta {
    if payload.trim() == "[DONE]" {
        return Delta::Done;
    }
    let Ok(v) = serde_json::from_str::<Value>(payload) else { return Delta::Ignore };
    if let Some(msg) = v.pointer("/error/message").and_then(Value::as_str) {
        return Delta::Error(msg.to_string());
    }
    match v.pointer("/choices/0/delta/content").and_then(Value::as_str) {
        Some(t) if !t.is_empty() => Delta::Text(t.to_string()),
        _ => Delta::Ignore,
    }
}

fn join_url(base: &str, path: &str) -> String {
    format!("{}/{}", base.trim_end_matches('/'), path.trim_start_matches('/'))
}

/// The JSON body and URL for a request (separate from sending so it can be tested).
pub fn build_body(cfg: &LlmConfig, system: &str, user: &UserMessage) -> (String, Value) {
    match cfg.wire {
        Wire::Anthropic => {
            let base = cfg.base_url.trim_end_matches('/');
            let url = if base.ends_with("/v1") { join_url(base, "messages") } else { join_url(base, "v1/messages") };
            let mut content: Vec<Value> = Vec::new();
            if let Some(img) = &user.image_jpeg_b64 {
                content.push(json!({"type":"image","source":{"type":"base64","media_type":"image/jpeg","data":img}}));
            }
            content.push(json!({"type":"text","text":user.text}));
            let body = json!({
                "model": cfg.model,
                "max_tokens": 900,
                "stream": true,
                // The resume + job description rarely change: let Anthropic cache them.
                "system": [{"type":"text","text":system,"cache_control":{"type":"ephemeral"}}],
                "messages": [{"role":"user","content":content}],
            });
            (url, body)
        }
        Wire::OpenAi => {
            let content = match &user.image_jpeg_b64 {
                Some(img) => json!([
                    {"type":"text","text":user.text},
                    {"type":"image_url","image_url":{"url":format!("data:image/jpeg;base64,{img}")}}
                ]),
                None => json!(user.text),
            };
            // No temperature / max_tokens: newer reasoning models reject them.
            let mut body = json!({
                "model": cfg.model,
                "stream": true,
                "messages": [
                    {"role":"system","content":system},
                    {"role":"user","content":content},
                ],
            });
            // gpt-oss on Groq "thinks" for seconds by default; short interview answers do not need it.
            if cfg.base_url.contains("api.groq.com") && cfg.model.contains("gpt-oss") {
                body["reasoning_effort"] = json!("low");
            }
            (join_url(&cfg.base_url, "chat/completions"), body)
        }
    }
}

fn build_request(client: &reqwest::Client, cfg: &LlmConfig, system: &str, user: &UserMessage) -> reqwest::RequestBuilder {
    let (url, body) = build_body(cfg, system, user);
    let rb = client.post(url).json(&body);
    match cfg.wire {
        Wire::Anthropic => rb.header("x-api-key", &cfg.api_key).header("anthropic-version", "2023-06-01"),
        Wire::OpenAi => {
            if cfg.api_key.is_empty() {
                rb
            } else {
                rb.bearer_auth(&cfg.api_key)
            }
        }
    }
}

const STALL_TIMEOUT: Duration = Duration::from_secs(20);

/// Stream an answer. `on_text` returns `false` to abort (answer superseded/cancelled).
/// `first_token_timeout` bounds the time until the first text arrives.
pub async fn stream_answer<F>(
    client: &reqwest::Client,
    cfg: &LlmConfig,
    system: &str,
    user: &UserMessage,
    first_token_timeout: Duration,
    mut on_text: F,
) -> Result<String, LlmError>
where
    F: FnMut(&str) -> bool,
{
    let started = Instant::now();
    let send = build_request(client, cfg, system, user).send();
    let resp = match tokio::time::timeout(first_token_timeout, send).await {
        Err(_) => return Err(LlmError::Timeout),
        Ok(Err(e)) => return Err(LlmError::Network(e.to_string())),
        Ok(Ok(r)) => r,
    };

    let status = resp.status();
    if !status.is_success() {
        let retry_after = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = resp.text().await.unwrap_or_default();
        return Err(LlmError::Http { status: status.as_u16(), body, retry_after });
    }

    let anthropic = cfg.wire == Wire::Anthropic;
    let mut reader = SseReader::default();
    let mut full = String::new();
    let mut stream = resp.bytes_stream();

    loop {
        let wait = if full.is_empty() {
            first_token_timeout.saturating_sub(started.elapsed()).max(Duration::from_millis(50))
        } else {
            STALL_TIMEOUT
        };
        let next = match tokio::time::timeout(wait, stream.next()).await {
            Err(_) => return if full.is_empty() { Err(LlmError::Timeout) } else { Ok(full) },
            Ok(n) => n,
        };
        let Some(chunk) = next else { break };
        let chunk = match chunk {
            Ok(c) => c,
            Err(e) => {
                return if full.is_empty() { Err(LlmError::Network(e.to_string())) } else { Ok(full) };
            }
        };
        for payload in reader.push(&chunk) {
            let delta = if anthropic { parse_anthropic(&payload) } else { parse_openai(&payload) };
            match delta {
                Delta::Text(t) => {
                    full.push_str(&t);
                    if !on_text(&t) {
                        return Ok(full);
                    }
                }
                Delta::Done => return if full.is_empty() { Err(LlmError::Empty) } else { Ok(full) },
                Delta::Error(m) => return Err(LlmError::Provider(m)),
                Delta::Ignore => {}
            }
        }
    }
    if full.trim().is_empty() {
        Err(LlmError::Empty)
    } else {
        Ok(full)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(wire: Wire) -> LlmConfig {
        LlmConfig { wire, base_url: "https://x.test/v1".into(), api_key: "k".into(), model: "m".into() }
    }

    #[test]
    fn sse_reader_handles_split_chunks_and_crlf() {
        let mut r = SseReader::default();
        assert!(r.push(b"event: x\r\ndata: {\"a\"").is_empty());
        let out = r.push(b":1}\r\n\r\ndata: [DONE]\n");
        assert_eq!(out, vec![r#"{"a":1}"#.to_string(), "[DONE]".to_string()]);
    }

    #[test]
    fn sse_reader_handles_multibyte_split() {
        let mut r = SseReader::default();
        let line = "data: {\"t\":\"héllo ✓\"}\n".as_bytes();
        let (a, b) = line.split_at(14);
        assert!(r.push(a).is_empty());
        let out = r.push(b);
        assert_eq!(out.len(), 1);
        assert!(out[0].contains("héllo ✓"));
    }

    #[test]
    fn anthropic_deltas() {
        let t = r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hi"}}"#;
        assert!(matches!(parse_anthropic(t), Delta::Text(s) if s == "Hi"));
        assert!(matches!(parse_anthropic(r#"{"type":"message_stop"}"#), Delta::Done));
        assert!(matches!(parse_anthropic(r#"{"type":"ping"}"#), Delta::Ignore));
        let e = r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#;
        assert!(matches!(parse_anthropic(e), Delta::Error(m) if m == "Overloaded"));
    }

    #[test]
    fn openai_deltas() {
        let t = r#"{"choices":[{"delta":{"content":"Yo"}}]}"#;
        assert!(matches!(parse_openai(t), Delta::Text(s) if s == "Yo"));
        assert!(matches!(parse_openai("[DONE]"), Delta::Done));
        assert!(matches!(parse_openai(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#), Delta::Ignore));
        assert!(matches!(parse_openai(r#"{"error":{"message":"bad key"}}"#), Delta::Error(m) if m == "bad key"));
    }

    #[test]
    fn anthropic_body_has_cache_and_image() {
        let user = UserMessage { text: "Q".into(), image_jpeg_b64: Some("AAAA".into()) };
        let (url, b) = build_body(&cfg(Wire::Anthropic), "SYS", &user);
        assert_eq!(url, "https://x.test/v1/messages");
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(b["messages"][0]["content"][0]["type"], "image");
        assert_eq!(b["messages"][0]["content"][0]["source"]["media_type"], "image/jpeg");
        assert_eq!(b["messages"][0]["content"][1]["text"], "Q");
        assert_eq!(b["stream"], true);
    }

    #[test]
    fn openai_body_text_and_image() {
        let (url, b) = build_body(&cfg(Wire::OpenAi), "SYS", &UserMessage { text: "Q".into(), image_jpeg_b64: None });
        assert_eq!(url, "https://x.test/v1/chat/completions");
        assert_eq!(b["messages"][1]["content"], "Q");
        assert!(b.get("temperature").is_none() && b.get("max_tokens").is_none());

        let (_, b2) = build_body(&cfg(Wire::OpenAi), "SYS", &UserMessage { text: "Q".into(), image_jpeg_b64: Some("AAAA".into()) });
        assert_eq!(b2["messages"][1]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
    }

    #[test]
    fn groq_gpt_oss_runs_with_low_reasoning_only() {
        let user = UserMessage { text: "Q".into(), image_jpeg_b64: None };
        let groq = LlmConfig { wire: Wire::OpenAi, base_url: "https://api.groq.com/openai/v1".into(), api_key: "k".into(), model: "openai/gpt-oss-120b".into() };
        assert_eq!(build_body(&groq, "S", &user).1["reasoning_effort"], "low");
        let other_model = LlmConfig { model: "llama-3.3-70b-versatile".into(), ..groq.clone() };
        assert!(build_body(&other_model, "S", &user).1.get("reasoning_effort").is_none());
        let other_host = LlmConfig { base_url: "https://api.openai.com/v1".into(), model: "gpt-oss-120b".into(), ..groq };
        assert!(build_body(&other_host, "S", &user).1.get("reasoning_effort").is_none());
    }

    #[test]
    fn url_joining() {
        assert_eq!(join_url("https://a.com/v1/", "/chat/completions"), "https://a.com/v1/chat/completions");
        assert_eq!(join_url("https://a.com", "v1/messages"), "https://a.com/v1/messages");
    }
}
