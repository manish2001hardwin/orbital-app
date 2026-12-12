import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { listen, UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { AppState, Profile, QuickAction, api } from "./lib/api";
import { Rich, splitAnswer } from "./lib/rich";
import Setup from "./components/Setup";

type Card =
  | { kind: "transcript"; key: string; text: string }
  | { kind: "question"; key: string; text: string }
  | {
      kind: "answer";
      key: string;
      id: number;
      label: string;
      raw: string;
      status: "streaming" | "done" | "error" | "stopped";
      sources: string[];
      via?: string;
      error?: string;
    }
  | { kind: "note"; key: string; text: string; tone: "info" | "error" };

type Action =
  | { type: "push"; card: Card }
  | { type: "answer-start"; id: number; label: string }
  | { type: "answer-via"; id: number; via: string }
  | { type: "answer-reset"; id: number }
  | { type: "answer-delta"; id: number; text: string }
  | { type: "answer-done"; id: number; answer: string; sources: string[] }
  | { type: "answer-error"; id: number; message: string }
  | { type: "stop-streaming" }
  | { type: "clear" };

const MAX_CARDS = 200;

function reducer(state: Card[], a: Action): Card[] {
  const upd = (id: number, f: (c: Extract<Card, { kind: "answer" }>) => Card) =>
    state.map((c) => (c.kind === "answer" && c.id === id ? f(c) : c));
  switch (a.type) {
    case "push":
      return [...state, a.card].slice(-MAX_CARDS);
    case "answer-start": {
      const stopped = state.map((c) => (c.kind === "answer" && c.status === "streaming" ? { ...c, status: "stopped" as const } : c));
      return [
        ...stopped,
        { kind: "answer" as const, key: `a${a.id}`, id: a.id, label: a.label, raw: "", status: "streaming" as const, sources: [] },
      ].slice(-MAX_CARDS);
    }
    case "answer-via":
      return upd(a.id, (c) => ({ ...c, via: a.via }));
    case "answer-reset":
      return upd(a.id, (c) => ({ ...c, raw: "" }));
    case "answer-delta":
      return upd(a.id, (c) => ({ ...c, raw: c.raw + a.text }));
    case "answer-done":
      return upd(a.id, (c) => ({
        ...c,
        status: "done" as const,
        raw: a.sources.length ? `${a.answer}\n<<SOURCES>>\n${a.sources.join("\n")}` : a.answer,
        sources: a.sources,
      }));
    case "answer-error":
      return upd(a.id, (c) => ({ ...c, status: "error" as const, error: a.message }));
    case "stop-streaming":
      return state.map((c) => (c.kind === "answer" && c.status === "streaming" ? { ...c, status: "stopped" as const } : c));
    case "clear":
      return [];
  }
}

function OrbitMark() {
  return (
    <span className="orbit-mark" aria-hidden="true">
      <span className="orbit-ring" />
      <span className="orbit-ellipse" />
    </span>
  );
}

const CHIPS: { id: QuickAction; label: string; primary?: boolean }[] = [
  { id: "what_to_answer", label: "What to answer?", primary: true },
  { id: "shorter", label: "Shorter" },
  { id: "clarify", label: "Clarify" },
  { id: "follow_up", label: "Follow-up" },
  { id: "recap", label: "Recap" },
];

interface ToastMsg {
  text: string;
  kind: "info" | "error" | "switch";
}

/** The small orbit ball shown while hidden. Click opens; drag moves. */
function Bubble({ unread, toast, onOpen }: { unread: boolean; toast: ToastMsg | null; onOpen: () => void }) {
  const down = useRef<{ x: number; y: number } | null>(null);
  return (
    <div className="bubble-stage">
      <div
        className={unread ? "bubble unread" : "bubble"}
        role="button"
        aria-label="Open ORBITAL"
        onPointerDown={(e) => {
          down.current = { x: e.screenX, y: e.screenY };
        }}
        onPointerMove={(e) => {
          const d = down.current;
          if (d && Math.hypot(e.screenX - d.x, e.screenY - d.y) > 4) {
            down.current = null;
            getCurrentWindow().startDragging().catch(() => {});
          }
        }}
        onPointerUp={() => {
          if (down.current) onOpen();
          down.current = null;
        }}
      >
        <OrbitMark />
      </div>
      {toast && <div className={`toast bubble-toast ${toast.kind}`}>{toast.text}</div>}
    </div>
  );
}

export default function App() {
  const [app, setApp] = useState<AppState | null>(null);
  const [cards, dispatch] = useReducer(reducer, []);
  const [input, setInput] = useState("");
  const [showSetup, setShowSetup] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [unread, setUnread] = useState(false);
  const [toast, setToast] = useState<ToastMsg | null>(null);
  const [quitArmed, setQuitArmed] = useState(false);
  const feedRef = useRef<HTMLDivElement>(null);
  const stickRef = useRef(true);
  const seq = useRef(0);
  const toastTimer = useRef<ReturnType<typeof setTimeout>>();
  const collapsedRef = useRef(false);
  collapsedRef.current = collapsed;

  const refresh = useCallback(() => {
    api
      .getState()
      .then((s) => {
        setApp(s);
        setCollapsed(s.collapsed);
      })
      .catch(() => {});
  }, []);

  const showToast = useCallback((t: ToastMsg) => {
    setToast(t);
    clearTimeout(toastTimer.current);
    toastTimer.current = setTimeout(() => setToast(null), 4500);
  }, []);

  const note = useCallback((text: string, tone: "info" | "error" = "info") => {
    dispatch({ type: "push", card: { kind: "note", key: `n${++seq.current}`, text, tone } });
  }, []);

  // First load: open Setup if nothing is connected yet or there is no resume.
  useEffect(() => {
    api
      .getState()
      .then((s) => {
        setApp(s);
        setCollapsed(s.collapsed);
        if (!s.providers.some((p) => p.connected) || !s.profile.resume_text.trim()) setShowSetup(true);
      })
      .catch((e) => note(`Could not start: ${e}`, "error"));
  }, [note]);

  // Make room for the notice while the window is just a bubble.
  useEffect(() => {
    if (collapsed) api.setBubbleWide(!!toast).catch(() => {});
  }, [collapsed, toast]);

  const quick = useCallback(
    (action: QuickAction) => {
      api.quickAction(action).catch((e) => note(String(e), "error"));
    },
    [note],
  );

  useEffect(() => {
    const subs: Promise<UnlistenFn>[] = [
      listen<{ text: string }>("transcript", (e) => dispatch({ type: "push", card: { kind: "transcript", key: `t${++seq.current}`, text: e.payload.text } })),
      listen<{ id: number; label: string }>("answer-start", (e) => dispatch({ type: "answer-start", ...e.payload })),
      listen<{ id: number; label: string; model: string }>("answer-via", (e) =>
        dispatch({ type: "answer-via", id: e.payload.id, via: `${e.payload.label} · ${e.payload.model}` }),
      ),
      listen<{ id: number }>("answer-reset", (e) => dispatch({ type: "answer-reset", id: e.payload.id })),
      listen<{ id: number; text: string }>("answer-delta", (e) => dispatch({ type: "answer-delta", ...e.payload })),
      listen<{ id: number; answer: string; sources: string[] }>("answer-done", (e) => {
        dispatch({ type: "answer-done", ...e.payload });
        if (collapsedRef.current) setUnread(true);
      }),
      listen<{ id: number; message: string }>("answer-error", (e) => {
        dispatch({ type: "answer-error", ...e.payload });
        if (collapsedRef.current) showToast({ text: e.payload.message, kind: "error" });
      }),
      listen("answer-cancelled", () => dispatch({ type: "stop-streaming" })),
      listen<{ from: string; to: string; reason: string }>("provider-switch", (e) =>
        showToast({ text: `Switched to ${e.payload.to} · ${e.payload.from}: ${e.payload.reason}`, kind: "switch" }),
      ),
      listen<{ text: string; kind: string }>("toast", (e) => showToast({ text: e.payload.text, kind: e.payload.kind === "error" ? "error" : "info" })),
      listen("state-changed", refresh),
      listen<boolean>("collapsed", (e) => {
        setCollapsed(e.payload);
        if (!e.payload) setUnread(false);
      }),
      listen("click-through", refresh),
    ];
    return () => {
      subs.forEach((p) => p.then((un) => un()).catch(() => {}));
    };
  }, [refresh, showToast]);

  useEffect(() => {
    const el = feedRef.current;
    if (el && stickRef.current) el.scrollTop = el.scrollHeight;
  }, [cards]);

  const onFeedScroll = () => {
    const el = feedRef.current;
    if (el) stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 60;
  };

  const send = () => {
    const q = input.trim();
    if (!q) return;
    setInput("");
    stickRef.current = true;
    dispatch({ type: "push", card: { kind: "question", key: `q${++seq.current}`, text: q } });
    api.ask(q).catch((e) => note(String(e), "error"));
  };

  const quit = () => {
    if (!quitArmed) {
      setQuitArmed(true);
      setTimeout(() => setQuitArmed(false), 3000);
      return;
    }
    getCurrentWindow().close();
  };

  const onProfileSaved = (profile: Profile) => setApp((a) => (a ? { ...a, profile } : a));

  if (collapsed) {
    return <Bubble unread={unread} toast={toast} onOpen={() => api.expand().catch(() => {})} />;
  }

  const streaming = cards.some((c) => c.kind === "answer" && c.status === "streaming");
  const connected = app?.providers.filter((p) => p.connected) ?? [];
  const activeValue = app && app.active_provider ? `${app.active_provider}|${app.active_model}` : "";

  let pill: { text: string; tone: "ok" | "warn" | "bad" | "idle" } = { text: "Starting…", tone: "idle" };
  if (app) {
    if (app.stt_state === "error") pill = { text: app.stt_message || "Speech engine error", tone: "bad" };
    else if (app.capture_error) pill = { text: app.capture_error, tone: "warn" };
    else if (!app.listening) pill = { text: "Paused — click to listen", tone: "idle" };
    else if (app.stt_state === "loading") pill = { text: "Loading speech model…", tone: "idle" };
    else if (app.device) pill = { text: "Listening to interviewer", tone: "ok" };
  }

  return (
    <div className="stage">
      <div className="toolbar" data-tauri-drag-region>
        <div className="brand" data-tauri-drag-region>
          <OrbitMark />
          <span className="wordmark" data-tauri-drag-region>ORBITAL</span>
        </div>
        <span className="sep" aria-hidden="true" />
        {connected.length > 0 ? (
          <select
            className="model-select"
            aria-label="Answer model"
            value={activeValue}
            onChange={(e) => {
              const [prov, ...rest] = e.target.value.split("|");
              api.selectModel(prov, rest.join("|")).catch((er) => note(String(er), "error"));
            }}
            onFocus={() => api.refreshModels().catch(() => {})}
          >
            {!connected.some((p) => `${p.id}|${p.chosen}` === activeValue || p.models.some((m) => `${p.id}|${m.id}` === activeValue)) && (
              <option value={activeValue}>{app?.active_model || "Choose a model"}</option>
            )}
            {connected.map((p) => (
              <optgroup key={p.id} label={p.label}>
                {p.models.map((m) => (
                  <option key={m.id} value={`${p.id}|${m.id}`}>
                    {m.label}
                    {m.vision ? " · image" : ""}
                  </option>
                ))}
              </optgroup>
            ))}
          </select>
        ) : (
          <button className="tool-btn accent" onClick={() => setShowSetup(true)}>
            Connect an AI model
          </button>
        )}
        <button className="tool-btn" onClick={() => api.collapse().catch(() => {})} title="Hide to a small bubble (Ctrl+Shift+Space)">
          Hide
        </button>
        <button className="tool-btn" onClick={() => setShowSetup(true)}>
          Setup
        </button>
        <button
          className="tool-btn"
          onClick={() => {
            dispatch({ type: "clear" });
            api.clearConversation().catch(() => {});
          }}
          title="Clear the conversation"
        >
          Clear
        </button>
        <span className="spacer" data-tauri-drag-region />
        {app?.click_through && <span className="chip warn">Click-through on · Ctrl+Shift+X</span>}
        <button className={quitArmed ? "icon-btn armed" : "icon-btn"} onClick={quit} aria-label="Quit ORBITAL" title={quitArmed ? "Click again to quit" : "Quit"}>
          {quitArmed ? "Quit?" : "×"}
        </button>
      </div>

      <main className="panel">
        <div className="feed" ref={feedRef} onScroll={onFeedScroll}>
          {cards.length === 0 && (
            <div className="empty">
              <div className="spark big">✧</div>
              <p>Listening to the interviewer. Answers appear here by themselves.</p>
              <p className="muted">Press “Screenshot” to read a question on your screen, or type one below.</p>
            </div>
          )}
          {cards.map((c) => {
            if (c.kind === "transcript")
              return (
                <div key={c.key} className="line">
                  <span className="who">Interviewer</span>
                  <span>{c.text}</span>
                </div>
              );
            if (c.kind === "question")
              return (
                <div key={c.key} className="line">
                  <span className="who">Question</span>
                  <span>{c.text}</span>
                </div>
              );
            if (c.kind === "note") return <div key={c.key} className={`note ${c.tone}`}>{c.text}</div>;
            const { answer, sources } = splitAnswer(c.raw);
            return (
              <section key={c.key} className={`answer ${c.status}`}>
                <div className="spark">✧</div>
                <div className="answer-main">
                  <div className="answer-label">
                    {c.label}
                    {c.via && <span className="via"> · {c.via}</span>}
                    {c.status === "streaming" && (
                      <span className="dots">
                        <i />
                        <i />
                        <i />
                      </span>
                    )}
                    {c.status === "stopped" && <span className="muted"> · stopped</span>}
                  </div>
                  {answer ? <Rich text={answer} /> : c.status === "streaming" && <p className="muted">Thinking…</p>}
                  {c.status === "error" && <div className="note error">{c.error}</div>}
                  {sources.length > 0 && (
                    <div className="sources">
                      <span>From your resume</span>
                      {sources.map((s, i) => (
                        <mark key={i}>{s}</mark>
                      ))}
                    </div>
                  )}
                </div>
              </section>
            );
          })}
        </div>

        {toast && <div className={`toast ${toast.kind}`}>{toast.text}</div>}

        <div className="actions">
          {CHIPS.map((c) => (
            <button key={c.id} className={c.primary ? "action primary" : "action"} onClick={() => quick(c.id)}>
              {c.label}
            </button>
          ))}
          <button className="action" onClick={() => api.screenshotAnswer().catch((e) => note(String(e), "error"))} title="Read the screen (Ctrl+Shift+S)">
            Screenshot
          </button>
          {streaming && (
            <button className="action" onClick={() => api.cancelAnswer()}>
              Stop
            </button>
          )}
        </div>

        <div className="prompt">
          <button
            className={`listen ${pill.tone}`}
            onClick={() => app && api.setListening(!app.listening).catch((e) => note(String(e), "error"))}
            title="Click to pause or resume listening"
          >
            <span className="dot" />
            {pill.text}
          </button>
          <input
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                send();
              }
            }}
            placeholder="Or type a question…"
            spellCheck={false}
          />
          <button className="send" onClick={send} aria-label="Send" disabled={!input.trim()}>
            ➤
          </button>
        </div>

        <div className="footer">
          <span className="api">
            <span className="dot violet" />
            {app?.active_model || "No model selected"}
          </span>
          <span className="muted right">v{app?.version ?? ""}</span>
        </div>
      </main>

      {showSetup && app && <Setup state={app} onProfileSaved={onProfileSaved} onClose={() => setShowSetup(false)} />}
    </div>
  );
}
