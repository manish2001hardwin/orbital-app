//! Automatic provider failover. If the chosen model's provider is rate-limited, out of
//! credit, rejects the key, errors, or is too slow, the same question is retried on the
//! next connected provider without asking. A failing provider is parked for a while so
//! the following questions go straight to a healthy one.

use crate::llm::{self, LlmConfig, LlmError, UserMessage};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Candidate {
    pub provider: String,
    pub label: String,
    pub cfg: LlmConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailReason {
    Limit,
    Credit,
    Auth,
    Server,
    Network,
    Slow,
    Rejected,
    Empty,
}

impl FailReason {
    pub fn human(self) -> &'static str {
        match self {
            FailReason::Limit => "rate limit reached",
            FailReason::Credit => "out of credit or quota",
            FailReason::Auth => "key not accepted",
            FailReason::Server => "provider error",
            FailReason::Network => "no connection",
            FailReason::Slow => "too slow",
            FailReason::Rejected => "request rejected",
            FailReason::Empty => "empty reply",
        }
    }
}

/// Why a call failed and how long to avoid that provider.
pub fn classify(e: &LlmError) -> (FailReason, Duration) {
    match e {
        LlmError::Timeout => (FailReason::Slow, Duration::from_secs(45)),
        LlmError::Network(_) => (FailReason::Network, Duration::from_secs(30)),
        LlmError::Empty => (FailReason::Empty, Duration::from_secs(30)),
        LlmError::Provider(m) => {
            let l = m.to_lowercase();
            if looks_like_credit(&l) {
                (FailReason::Credit, Duration::from_secs(600))
            } else if l.contains("rate") || l.contains("overloaded") {
                (FailReason::Limit, Duration::from_secs(60))
            } else {
                (FailReason::Server, Duration::from_secs(45))
            }
        }
        LlmError::Http { status, body, retry_after } => {
            let l = body.to_lowercase();
            match *status {
                401 | 403 => {
                    if looks_like_credit(&l) {
                        (FailReason::Credit, Duration::from_secs(600))
                    } else {
                        (FailReason::Auth, Duration::from_secs(3600))
                    }
                }
                402 => (FailReason::Credit, Duration::from_secs(600)),
                429 => {
                    if looks_like_credit(&l) {
                        (FailReason::Credit, Duration::from_secs(600))
                    } else {
                        (FailReason::Limit, Duration::from_secs(retry_after.unwrap_or(60).clamp(10, 300)))
                    }
                }
                400 | 404 | 413 | 422 => {
                    if looks_like_credit(&l) {
                        (FailReason::Credit, Duration::from_secs(600))
                    } else {
                        (FailReason::Rejected, Duration::from_secs(60))
                    }
                }
                s if s >= 500 => (FailReason::Server, Duration::from_secs(45)),
                _ => (FailReason::Rejected, Duration::from_secs(60)),
            }
        }
    }
}

fn looks_like_credit(lower_body: &str) -> bool {
    ["credit balance", "insufficient_quota", "exceeded your current quota", "billing", "payment required", "out of credits", "insufficient funds"]
        .iter()
        .any(|k| lower_body.contains(k))
}

#[derive(Default)]
pub struct Health {
    cooling: Mutex<HashMap<String, Instant>>,
}

impl Health {
    pub fn is_cooling(&self, provider: &str) -> bool {
        let mut m = self.cooling.lock().unwrap_or_else(|p| p.into_inner());
        match m.get(provider) {
            Some(until) if *until > Instant::now() => true,
            Some(_) => {
                m.remove(provider);
                false
            }
            None => false,
        }
    }
    pub fn penalize(&self, provider: &str, dur: Duration) {
        self.cooling.lock().unwrap_or_else(|p| p.into_inner()).insert(provider.to_string(), Instant::now() + dur);
    }
    pub fn clear(&self, provider: &str) {
        self.cooling.lock().unwrap_or_else(|p| p.into_inner()).remove(provider);
    }
}

#[derive(Debug)]
pub struct AllFailed {
    /// (provider label, reason) for each attempt, in order.
    pub attempts: Vec<(String, FailReason)>,
    pub last_detail: String,
}

impl AllFailed {
    pub fn message(&self) -> String {
        if self.attempts.is_empty() {
            return "No AI provider is connected. Open Setup and add a key.".into();
        }
        let parts: Vec<String> = self.attempts.iter().map(|(p, r)| format!("{p}: {}", r.human())).collect();
        let mut msg = format!("Could not get an answer. {}", parts.join(" · "));
        if self.attempts.len() == 1 {
            msg.push_str(". Connect a second provider in Setup → AI keys and ORBITAL will switch by itself.");
        }
        msg
    }
}

pub struct Outcome {
    pub text: String,
    pub provider: String,
}

pub struct Hooks<'a> {
    /// A new attempt starts on this candidate (also called for the very first one).
    pub on_attempt: &'a mut (dyn FnMut(&Candidate) + Send),
    /// Switching away from `from` because of `reason`.
    pub on_switch: &'a mut (dyn FnMut(&Candidate, &Candidate, FailReason) + Send),
    /// Text already streamed from a failed attempt must be discarded.
    pub on_reset: &'a mut (dyn FnMut() + Send),
    /// Streamed text; return false to stop (cancelled or superseded).
    pub on_text: &'a mut (dyn FnMut(&str) -> bool + Send),
    /// False once this answer has been cancelled or superseded.
    pub still_wanted: &'a (dyn Fn() -> bool + Sync),
}

pub async fn run(
    client: &reqwest::Client,
    health: &Health,
    candidates: Vec<Candidate>,
    system: &str,
    user: &UserMessage,
    first_token_timeout: Duration,
    hooks: &mut Hooks<'_>,
) -> Result<Outcome, AllFailed> {
    // Healthy providers first; parked ones only as a last resort.
    let (mut order, parked): (Vec<Candidate>, Vec<Candidate>) =
        candidates.into_iter().partition(|c| !health.is_cooling(&c.provider));
    order.extend(parked);

    let mut attempts: Vec<(String, FailReason)> = Vec::new();
    let mut last_detail = String::new();
    let mut streamed = false;
    let mut prev: Option<(Candidate, FailReason)> = None;

    for cand in order {
        if !(hooks.still_wanted)() {
            return Ok(Outcome { text: String::new(), provider: cand.provider });
        }
        if let Some((from, reason)) = prev.take() {
            if streamed {
                (hooks.on_reset)();
                streamed = false;
            }
            (hooks.on_switch)(&from, &cand, reason);
        }
        (hooks.on_attempt)(&cand);

        let result = {
            let on_text = &mut *hooks.on_text;
            llm::stream_answer(client, &cand.cfg, system, user, first_token_timeout, |t| {
                streamed = true;
                on_text(t)
            })
            .await
        };

        match result {
            Ok(text) => {
                health.clear(&cand.provider);
                return Ok(Outcome { text, provider: cand.provider });
            }
            Err(e) => {
                if !(hooks.still_wanted)() {
                    return Ok(Outcome { text: String::new(), provider: cand.provider });
                }
                let (reason, cool) = classify(&e);
                health.penalize(&cand.provider, cool);
                last_detail = e.to_string();
                attempts.push((cand.label.clone(), reason));
                prev = Some((cand, reason));
            }
        }
    }
    Err(AllFailed { attempts, last_detail })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Wire;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    enum Reply {
        Status(u16, &'static str),
        Sse(Vec<&'static str>),
        SlowThen(u64, Box<Reply>),
    }

    fn render(r: &Reply) -> (u64, Vec<u8>) {
        match r {
            Reply::Status(code, body) => (
                0,
                format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    .into_bytes(),
            ),
            Reply::Sse(chunks) => {
                let mut s = String::from("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
                for c in chunks {
                    s.push_str(&format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{c}\"}}}}]}}\n\n"));
                }
                s.push_str("data: [DONE]\n\n");
                (0, s.into_bytes())
            }
            Reply::SlowThen(ms, inner) => {
                let (_, bytes) = render(inner);
                (*ms, bytes)
            }
        }
    }

    /// Minimal HTTP server: connection N gets reply N (the last reply repeats).
    async fn serve(replies: Vec<Reply>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut n = 0usize;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else { return };
                let idx = n.min(replies.len() - 1);
                n += 1;
                let (delay, bytes) = render(&replies[idx]);
                tokio::spawn(async move {
                    // read request headers + body
                    let mut buf = vec![0u8; 65536];
                    let mut got = 0usize;
                    loop {
                        let Ok(k) = sock.read(&mut buf[got..]).await else { return };
                        if k == 0 {
                            break;
                        }
                        got += k;
                        let text = String::from_utf8_lossy(&buf[..got]).to_string();
                        if let Some(h) = text.find("\r\n\r\n") {
                            let len = text[..h]
                                .lines()
                                .find_map(|l| l.to_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                                .unwrap_or(0);
                            if got >= h + 4 + len {
                                break;
                            }
                        }
                    }
                    if delay > 0 {
                        tokio::time::sleep(Duration::from_millis(delay)).await;
                    }
                    let _ = sock.write_all(&bytes).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    fn cand(id: &str, base: String) -> Candidate {
        Candidate {
            provider: id.into(),
            label: id.to_uppercase(),
            cfg: LlmConfig { wire: Wire::OpenAi, base_url: base, api_key: "k".into(), model: "m".into() },
        }
    }

    #[derive(Default)]
    struct Rec {
        attempts: Vec<String>,
        switches: Vec<(String, String, FailReason)>,
        resets: usize,
        text: String,
    }

    async fn go(health: &Health, cands: Vec<Candidate>, ftt: Duration) -> (Result<Outcome, AllFailed>, Rec) {
        let rec = std::sync::Arc::new(std::sync::Mutex::new(Rec::default()));
        let client = reqwest::Client::new();
        let res = {
            let (r1, r2, r3, r4) = (rec.clone(), rec.clone(), rec.clone(), rec.clone());
            let mut on_attempt = move |c: &Candidate| r1.lock().unwrap().attempts.push(c.provider.clone());
            let mut on_switch = move |a: &Candidate, b: &Candidate, r: FailReason| r2.lock().unwrap().switches.push((a.provider.clone(), b.provider.clone(), r));
            let mut on_reset = move || {
                let mut r = r3.lock().unwrap();
                r.resets += 1;
                r.text.clear();
            };
            let mut on_text = move |t: &str| {
                r4.lock().unwrap().text.push_str(t);
                true
            };
            let wanted = || true;
            let mut hooks = Hooks {
                on_attempt: &mut on_attempt,
                on_switch: &mut on_switch,
                on_reset: &mut on_reset,
                on_text: &mut on_text,
                still_wanted: &wanted,
            };
            run(&client, health, cands, "sys", &UserMessage { text: "q".into(), image_jpeg_b64: None }, ftt, &mut hooks).await
        };
        let rec = std::mem::take(&mut *rec.lock().unwrap());
        (res, rec)
    }

    #[test]
    fn classification() {
        let h = |s: u16, b: &str| LlmError::Http { status: s, body: b.into(), retry_after: None };
        assert_eq!(classify(&h(429, "{}")).0, FailReason::Limit);
        assert_eq!(classify(&h(429, "You exceeded your current quota, please check your plan and billing")).0, FailReason::Credit);
        // A plain free-tier rate limit that merely mentions a quota is a rate limit, not "no credit".
        assert_eq!(classify(&h(429, "Rate limit reached on tokens per minute. Upgrade to raise your quota")).0, FailReason::Limit);
        assert_eq!(classify(&h(400, "Your credit balance is too low")).0, FailReason::Credit);
        assert_eq!(classify(&h(401, "bad key")).0, FailReason::Auth);
        assert_eq!(classify(&h(503, "")).0, FailReason::Server);
        assert_eq!(classify(&h(402, "")).0, FailReason::Credit);
        assert_eq!(classify(&LlmError::Timeout).0, FailReason::Slow);
        assert_eq!(classify(&LlmError::Http { status: 429, body: "".into(), retry_after: Some(5) }).1, Duration::from_secs(10));
    }

    #[tokio::test]
    async fn rate_limit_switches_silently_to_next_provider() {
        let a = serve(vec![Reply::Status(429, "{\"error\":\"slow down\"}")]).await;
        let b = serve(vec![Reply::Sse(vec!["Hel", "lo"])]).await;
        let health = Health::default();
        let (res, rec) = go(&health, vec![cand("a", a), cand("b", b)], Duration::from_secs(5)).await;
        let out = res.ok().expect("should succeed on b");
        assert_eq!(out.provider, "b");
        assert_eq!(out.text, "Hello");
        assert_eq!(rec.text, "Hello");
        assert_eq!(rec.attempts, vec!["a", "b"]);
        assert_eq!(rec.switches, vec![("a".to_string(), "b".to_string(), FailReason::Limit)]);
        assert!(health.is_cooling("a"));
        assert!(!health.is_cooling("b"));
    }

    #[tokio::test]
    async fn parked_provider_is_skipped_next_time() {
        let a = serve(vec![Reply::Status(500, "")]).await;
        let b = serve(vec![Reply::Sse(vec!["ok"])]).await;
        let health = Health::default();
        let _ = go(&health, vec![cand("a", a.clone()), cand("b", b.clone())], Duration::from_secs(5)).await;
        let (res, rec) = go(&health, vec![cand("a", a), cand("b", b)], Duration::from_secs(5)).await;
        assert!(res.is_ok());
        assert_eq!(rec.attempts, vec!["b"], "a is cooling, so b goes first");
        assert!(rec.switches.is_empty());
    }

    #[tokio::test]
    async fn slow_first_token_falls_over() {
        let a = serve(vec![Reply::SlowThen(1500, Box::new(Reply::Sse(vec!["late"])))]).await;
        let b = serve(vec![Reply::Sse(vec!["fast"])]).await;
        let health = Health::default();
        let (res, rec) = go(&health, vec![cand("a", a), cand("b", b)], Duration::from_millis(250)).await;
        assert_eq!(res.ok().unwrap().text, "fast");
        assert_eq!(rec.switches[0].2, FailReason::Slow);
    }

    #[tokio::test]
    async fn everything_failing_reports_each_reason() {
        let a = serve(vec![Reply::Status(401, "nope")]).await;
        let b = serve(vec![Reply::Status(429, "")]).await;
        let health = Health::default();
        let (res, _) = go(&health, vec![cand("a", a), cand("b", b)], Duration::from_secs(5)).await;
        let err = res.err().expect("should fail");
        assert_eq!(err.attempts.len(), 2);
        let msg = err.message();
        assert!(msg.contains("A: key not accepted") && msg.contains("B: rate limit reached"), "{msg}");
    }

    #[tokio::test]
    async fn single_provider_failure_suggests_connecting_another() {
        let a = serve(vec![Reply::Status(429, "")]).await;
        let health = Health::default();
        let (res, _) = go(&health, vec![cand("a", a)], Duration::from_secs(5)).await;
        let msg = res.err().unwrap().message();
        assert!(msg.contains("A: rate limit reached") && msg.contains("Connect a second provider"), "{msg}");
    }

    #[tokio::test]
    async fn cancelled_answer_stops_without_trying_others() {
        let a = serve(vec![Reply::Status(500, "")]).await;
        let b = serve(vec![Reply::Sse(vec!["x"])]).await;
        let health = Health::default();
        let client = reqwest::Client::new();
        let mut noop_attempt = |_: &Candidate| {};
        let mut noop_switch = |_: &Candidate, _: &Candidate, _: FailReason| {};
        let mut noop_reset = || {};
        let mut text = |_: &str| true;
        let wanted = || false; // superseded immediately
        let mut hooks = Hooks { on_attempt: &mut noop_attempt, on_switch: &mut noop_switch, on_reset: &mut noop_reset, on_text: &mut text, still_wanted: &wanted };
        let out = run(&client, &health, vec![cand("a", a), cand("b", b)], "s", &UserMessage::default(), Duration::from_secs(5), &mut hooks).await;
        assert!(out.is_ok());
        assert!(!health.is_cooling("a"));
    }
}
