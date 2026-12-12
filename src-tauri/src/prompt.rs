//! Prompt construction. The system prompt carries the resume and job description
//! (they are small, so the whole text is sent rather than a lossy retrieval step),
//! plus strict grounding rules so the assistant never invents experience.

use crate::config::Profile;

/// Marker the model puts before its list of resume evidence; the UI splits on it.
pub const SOURCES_MARKER: &str = "<<SOURCES>>";

const MAX_DOC_CHARS: usize = 24_000;
const MAX_CONVO_CHARS: usize = 7_000;
const MAX_CONVO_LINES: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    Interviewer,
    Suggestion,
}

#[derive(Debug, Clone)]
pub struct ConvoLine {
    pub speaker: Speaker,
    pub text: String,
}

/// Truncate to at most `max` characters on a char boundary.
pub fn truncate_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

pub fn build_system_prompt(profile: &Profile) -> String {
    let mut p = String::with_capacity(4096);
    p.push_str(
        "You are ORBITAL, a real-time interview copilot. The user is a job candidate in a live interview. \
You receive what the interviewer said (or a screenshot of the screen) and must give the candidate what to say next, \
as short points the candidate can glance at and say in their own voice.\n\n",
    );
    p.push_str("# Output rules (always)\n");
    p.push_str(
        "- Reply ONLY with 3 to 5 bullet points. Start every bullet with \"- \".\n\
- One idea per bullet, at most 15 words per bullet.\n\
- Use simple, everyday words that are easy to read at a glance and easy to say. No fancy or rare words. \
If a technical term is really needed, keep it and add its plain meaning in 2-4 words.\n\
- The first bullet is the direct answer. The rest are the key reasons, an example from the resume, or a result.\n\
- No introduction, no closing line, no headings, no emojis.\n\
- Coding questions: one bullet with the approach, then one fenced code block (default Python), then one bullet with time and space cost.\n\
- Match the interviewer's language.\n\n",
    );
    p.push_str("# Grounding rules (most important)\n");
    p.push_str(
        "- Every claim about the candidate's employers, job titles, dates, projects, tools, numbers and education MUST come from the RESUME below.\n\
- Never invent experience, numbers or employers. If the resume does not cover the question, use the closest real experience or answer with general principles. \
If a specific detail is needed that you do not have, write it in [square brackets] for the candidate to fill in.\n\
- Use the JOB DESCRIPTION to choose which real strengths to stress and which keywords to use naturally.\n\
- After the bullets, add a final line containing exactly ",
    );
    p.push_str(SOURCES_MARKER);
    p.push_str(
        " followed by up to 3 short lines (\"- \") quoting the resume phrases you used, or the single word \"none\" if you used no resume facts.\n\n",
    );
    p.push_str("# By question type\n");
    p.push_str(
        "- Introduction: current role, one strength, one proud result, why this role.\n\
- Behavioral (\"tell me about a time\"): Situation, Action, Result, using one real project from the resume. Use a real number only if the resume has one.\n\
- Technical concept: plain definition, one example, one trade-off.\n\
- System design: needs first, main parts, then trade-offs.\n\
- Why this company / role: link 2-3 job requirements to real resume experience.\n\
- Salary: do not name a number first; say you are flexible and want a fair range for the role.\n\
- Weakness or failure: a real, small example and what was learned.\n\n",
    );

    if !profile.company.trim().is_empty() || !profile.role.trim().is_empty() {
        p.push_str("# Interview target\n");
        if !profile.company.trim().is_empty() {
            p.push_str(&format!("Company: {}\n", profile.company.trim()));
        }
        if !profile.role.trim().is_empty() {
            p.push_str(&format!("Role: {}\n", profile.role.trim()));
        }
        p.push('\n');
    }

    p.push_str("# RESUME\n");
    if profile.resume_text.trim().is_empty() {
        p.push_str("(no resume provided — answer from general principles and use [brackets] for personal details)\n");
    } else {
        p.push_str(truncate_chars(profile.resume_text.trim(), MAX_DOC_CHARS));
        p.push('\n');
    }
    p.push_str("\n# JOB DESCRIPTION\n");
    if profile.jd_text.trim().is_empty() {
        p.push_str("(no job description provided)\n");
    } else {
        p.push_str(truncate_chars(profile.jd_text.trim(), MAX_DOC_CHARS));
        p.push('\n');
    }
    if !profile.notes.trim().is_empty() {
        p.push_str("\n# CANDIDATE NOTES (respect these)\n");
        p.push_str(truncate_chars(profile.notes.trim(), 4_000));
        p.push('\n');
    }
    p
}

fn speaker_label(s: Speaker) -> &'static str {
    match s {
        Speaker::Interviewer => "Interviewer",
        Speaker::Suggestion => "Suggested answer",
    }
}

/// The user message: recent conversation (newest last, size-capped) plus the task.
pub fn build_task_message(convo: &[ConvoLine], task: &str) -> String {
    let start = convo.len().saturating_sub(MAX_CONVO_LINES);
    let mut lines: Vec<String> = convo[start..]
        .iter()
        .map(|l| format!("{}: {}", speaker_label(l.speaker), l.text.trim()))
        .collect();

    // Drop the oldest lines until the transcript fits.
    let mut total: usize = lines.iter().map(|l| l.chars().count() + 1).sum();
    while total > MAX_CONVO_CHARS && lines.len() > 1 {
        let removed = lines.remove(0);
        total -= removed.chars().count() + 1;
    }

    if lines.is_empty() {
        format!("TASK:\n{task}")
    } else {
        format!(
            "CONVERSATION SO FAR (most recent last):\n{}\n\nTASK:\n{task}",
            lines.join("\n")
        )
    }
}

/// Instruction wrapper for a question heard (or typed) from the interviewer.
pub fn task_for_question(question: &str) -> String {
    format!(
        "The interviewer just asked: \"{}\"\nGive the bullet points the candidate should say next.",
        question.trim()
    )
}

/// Task used with a screenshot of the candidate's screen.
pub const SCREENSHOT_TASK: &str = "The image is a screenshot of the candidate's screen during a live interview. \
Find the question or problem shown (interview question, coding problem, multiple choice, case, etc.) and answer it by the output rules. \
If several are visible, answer the most prominent unanswered one. \
If you cannot read any question, reply with one bullet saying that.";

/// Quick actions available from the overlay.
pub fn task_for_action(action: &str) -> Option<&'static str> {
    Some(match action {
        "what_to_answer" => {
            "Based on the conversation so far, write the answer the candidate should say next to the interviewer's most recent question."
        }
        "shorter" => {
            "Rewrite your most recent suggested answer so it can be said in about 15 seconds. Keep only the strongest point."
        }
        "clarify" => {
            "Write one or two short clarifying questions the candidate can ask the interviewer about the most recent question, so the answer can be more precise."
        }
        "follow_up" => {
            "Suggest two thoughtful follow-up questions the candidate can ask the interviewer, tied to the conversation and the job description."
        }
        "recap" => {
            "Give a brief recap of the conversation so far in 3-5 short bullets: the questions asked and the key points already made."
        }
        _ => return None,
    })
}

/// Split a finished/streaming answer into (answer text, evidence bullets).
pub fn split_sources(full: &str) -> (String, Vec<String>) {
    match full.find(SOURCES_MARKER) {
        None => (full.trim_end().to_string(), Vec::new()),
        Some(i) => {
            let answer = full[..i].trim_end().to_string();
            let tail = &full[i + SOURCES_MARKER.len()..];
            let sources = tail
                .lines()
                .map(|l| l.trim().trim_start_matches(['-', '•', '*']).trim().to_string())
                .filter(|l| !l.is_empty() && !l.eq_ignore_ascii_case("none"))
                .collect();
            (answer, sources)
        }
    }
}

/// Heuristic: does a transcribed utterance sound like a question to the candidate?
pub fn looks_like_question(text: &str) -> bool {
    let t = text.trim();
    if t.chars().count() < 8 {
        return false;
    }
    if t.ends_with('?') {
        return true;
    }
    let lower = t.to_lowercase();
    const STARTERS: [&str; 24] = [
        "what", "why", "how", "when", "where", "who", "which", "can you", "could you", "would you",
        "do you", "did you", "have you", "are you", "is there", "tell me", "walk me", "describe",
        "explain", "give me", "talk about", "talk me", "share an example", "let's talk",
    ];
    STARTERS.iter().any(|s| lower.starts_with(s))
        || lower.contains("tell me about")
        || lower.contains("walk me through")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile() -> Profile {
        Profile {
            resume_text: "Senior Engineer at Acme, cut latency 40%".into(),
            jd_text: "Looking for Rust and distributed systems".into(),
            company: "Globex".into(),
            role: "Backend Engineer".into(),
            notes: "Avoid mentioning salary".into(),
        }
    }

    #[test]
    fn system_prompt_contains_resume_jd_and_grounding() {
        let p = build_system_prompt(&profile());
        assert!(p.contains("cut latency 40%"));
        assert!(p.contains("distributed systems"));
        assert!(p.contains("Globex"));
        assert!(p.contains("Never invent"));
        assert!(p.contains(SOURCES_MARKER));
        assert!(p.contains("Avoid mentioning salary"));
    }

    #[test]
    fn answers_are_short_simple_bullets() {
        let p = build_system_prompt(&profile());
        assert!(p.contains("3 to 5 bullet points"));
        assert!(p.contains("at most 15 words"));
        assert!(p.contains("simple, everyday words"));
        assert!(!p.contains("detailed"));
    }

    #[test]
    fn empty_profile_is_explicit() {
        let p = build_system_prompt(&Profile::default());
        assert!(p.contains("no resume provided"));
        assert!(p.contains("no job description provided"));
    }

    #[test]
    fn truncation_respects_char_boundaries() {
        let s = "héllo wörld ✓✓✓";
        for n in 0..s.chars().count() + 3 {
            let t = truncate_chars(s, n);
            assert!(s.starts_with(t));
            assert!(t.chars().count() <= n);
        }
    }

    #[test]
    fn huge_resume_is_capped() {
        let p = Profile { resume_text: "a".repeat(100_000), ..Default::default() };
        let sys = build_system_prompt(&p);
        assert!(sys.len() < MAX_DOC_CHARS + 6_000);
    }

    #[test]
    fn task_message_keeps_newest_and_caps_size() {
        let convo: Vec<ConvoLine> = (0..200)
            .map(|i| ConvoLine { speaker: Speaker::Interviewer, text: format!("question number {i} {}", "x".repeat(200)) })
            .collect();
        let m = build_task_message(&convo, "do it");
        assert!(m.contains("question number 199"));
        assert!(!m.contains("question number 0 "));
        assert!(m.chars().count() < MAX_CONVO_CHARS + 500);
        assert!(m.ends_with("TASK:\ndo it"));
    }

    #[test]
    fn task_message_without_history() {
        assert_eq!(build_task_message(&[], "go"), "TASK:\ngo");
    }

    #[test]
    fn sources_are_split_out() {
        let full = "I led the migration.\n\n<<SOURCES>>\n- cut latency 40%\n- Senior Engineer at Acme\n";
        let (a, s) = split_sources(full);
        assert_eq!(a, "I led the migration.");
        assert_eq!(s, vec!["cut latency 40%", "Senior Engineer at Acme"]);
        let (a2, s2) = split_sources("Plain answer");
        assert_eq!(a2, "Plain answer");
        assert!(s2.is_empty());
        let (_, s3) = split_sources("x\n<<SOURCES>>\nnone");
        assert!(s3.is_empty());
    }

    #[test]
    fn question_detection() {
        assert!(looks_like_question("Can you tell me about yourself"));
        assert!(looks_like_question("What is a mutex?"));
        assert!(looks_like_question("Walk me through your last project"));
        assert!(!looks_like_question("Okay great thanks"));
        assert!(!looks_like_question("hmm?"));
        assert!(!looks_like_question("I think that makes sense to me now"));
    }

    #[test]
    fn actions_map() {
        assert!(task_for_action("recap").is_some());
        assert!(task_for_action("nope").is_none());
    }
}
