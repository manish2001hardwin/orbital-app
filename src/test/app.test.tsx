import { readFileSync } from "node:fs";
import { afterEach, describe, expect, it } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import App from "../App";
import { splitAnswer } from "../lib/rich";

const models = (ids: string[], vision = true) => ids.map((id, i) => ({ id, label: id, vision, created: 100 - i }));

function makeState(over: Record<string, unknown> = {}) {
  return {
    providers: [
      { id: "anthropic", label: "Anthropic (Claude)", key_url: "https://platform.claude.com/settings/keys", connected: true, models: models(["claude-haiku-5-5", "claude-sonnet-5-5"]), chosen: "claude-haiku-5-5" },
      { id: "groq", label: "Groq", key_url: "https://console.groq.com/keys", connected: true, models: models(["llama-3.3-70b-versatile"], false), chosen: "llama-3.3-70b-versatile" },
      { id: "openai", label: "OpenAI", key_url: "https://platform.openai.com/api-keys", connected: false, models: [], chosen: null },
    ],
    active_provider: "anthropic",
    active_model: "claude-haiku-5-5",
    profile: { resume_text: "Senior engineer at Acme", jd_text: "Rust role", company: "", role: "", notes: "" },
    listening: true,
    stt_state: "ready",
    stt_message: "",
    device: "Speakers (Realtek)",
    capture_error: null,
    collapsed: false,
    click_through: false,
    version: "0.2.0",
    ...over,
  };
}

let calls: { cmd: string; args: any }[] = [];
let current = makeState();

function setup(state = makeState(), extra: (cmd: string, args: any) => unknown = () => undefined) {
  calls = [];
  current = state;
  mockWindows("main");
  mockIPC(
    (cmd, args) => {
      calls.push({ cmd, args });
      const over = extra(cmd, args);
      if (over !== undefined) return over;
      if (cmd === "get_state") return current;
      if (cmd === "ask") return 1;
      if (cmd === "quick_action") return 2;
      return null;
    },
    { shouldMockEvents: true },
  );
}

afterEach(() => {
  cleanup();
  clearMocks();
});

describe("splitAnswer", () => {
  it("separates evidence and hides a partial marker while streaming", () => {
    expect(splitAnswer("Hello\n<<SOURCES>>\n- built X\n- led Y")).toEqual({ answer: "Hello", sources: ["built X", "led Y"] });
    expect(splitAnswer("Hello <<SOU").answer).toBe("Hello");
    expect(splitAnswer("a < b is true").answer).toBe("a < b is true");
    expect(splitAnswer("x\n<<SOURCES>>\nnone").sources).toEqual([]);
  });
});

describe("look and feel", () => {
  it("uses the arrow cursor everywhere, so buttons never turn into a hand", () => {
    const css = readFileSync("src/styles.css", "utf8");
    expect(css).toMatch(/\*\s*\{\s*cursor:\s*default\s*!important/);
    expect(css).not.toMatch(/cursor:\s*pointer/);
  });
});

describe("App", () => {
  it("opens Setup on first run when nothing is connected", async () => {
    setup(makeState({ providers: makeState().providers.map((p) => ({ ...p, connected: false, models: [] })), active_provider: "", active_model: "" }));
    render(<App />);
    expect(await screen.findByText("Anthropic (Claude)", { selector: ".prov-name" })).toBeTruthy();
    expect(screen.getAllByRole("button", { name: /Get key/ }).length).toBe(3);
  });

  it("Get key opens the provider's page through the backend", async () => {
    setup(makeState({ providers: makeState().providers.map((p) => ({ ...p, connected: false, models: [] })), active_provider: "", active_model: "" }));
    render(<App />);
    const rows = await screen.findAllByRole("button", { name: /Get key/ });
    fireEvent.click(rows[1]);
    await waitFor(() => expect(calls.some((c) => c.cmd === "open_key_page" && c.args.provider === "groq")).toBe(true));
  });

  it("connects a provider as soon as a key is pasted", async () => {
    const disconnected = makeState({ providers: makeState().providers.map((p) => ({ ...p, connected: false, models: [] })), active_provider: "", active_model: "" });
    setup(disconnected, (cmd) => (cmd === "connect_provider" ? models(["gpt-4o-mini"]) : undefined));
    render(<App />);
    const inputs = await screen.findAllByPlaceholderText("Paste your API key");
    fireEvent.change(inputs[2], { target: { value: "sk-test-abcdefghijklmnop" } });
    await waitFor(() => expect(calls.some((c) => c.cmd === "connect_provider" && c.args.provider === "openai" && c.args.key === "sk-test-abcdefghijklmnop")).toBe(true), { timeout: 3000 });
  });

  it("shows a clear error when the key is rejected", async () => {
    const disconnected = makeState({ providers: makeState().providers.map((p) => ({ ...p, connected: false, models: [] })), active_provider: "", active_model: "" });
    setup(disconnected, (cmd) => (cmd === "connect_provider" ? Promise.reject("That key was not accepted.") : undefined));
    render(<App />);
    const inputs = await screen.findAllByPlaceholderText("Paste your API key");
    fireEvent.change(inputs[0], { target: { value: "bad-key-bad-key-bad-key" } });
    expect(await screen.findByText("That key was not accepted.", {}, { timeout: 3000 })).toBeTruthy();
  });

  it("main screen lists every connected provider's models and switches on selection", async () => {
    setup();
    render(<App />);
    const select = (await screen.findByLabelText("Answer model")) as HTMLSelectElement;
    const groups = Array.from(select.querySelectorAll("optgroup")).map((g) => g.label);
    expect(groups).toEqual(["Anthropic (Claude)", "Groq"]);
    expect(within(select).getByText("claude-sonnet-5-5 · image")).toBeTruthy();
    fireEvent.change(select, { target: { value: "groq|llama-3.3-70b-versatile" } });
    await waitFor(() => expect(calls.some((c) => c.cmd === "select_model" && c.args.provider === "groq" && c.args.model === "llama-3.3-70b-versatile")).toBe(true));
  });

  it("has no speech, length or capture options to answer", async () => {
    setup();
    render(<App />);
    await screen.findByLabelText("Answer model");
    fireEvent.click(screen.getByText("Setup"));
    await screen.findByText("AI keys");
    expect(screen.queryByText(/Speech/i)).toBeNull();
    expect(screen.queryByText(/screen capture/i)).toBeNull();
    expect(screen.queryByText(/automatically when/i)).toBeNull();
  });

  it("resume and JD uploads are real centered buttons", async () => {
    setup();
    render(<App />);
    await screen.findByLabelText("Answer model");
    fireEvent.click(screen.getByText("Setup"));
    const buttons = await screen.findAllByRole("button", { name: /Replace file|Upload file/ });
    expect(buttons.length).toBe(2);
    expect(buttons[0].className).toContain("btn");
    expect(buttons[0].closest(".doc-actions")).toBeTruthy();
  });

  it("streams an answer with sources and shows which model answered", async () => {
    setup();
    render(<App />);
    const input = await screen.findByPlaceholderText(/Or type a question/);
    fireEvent.change(input, { target: { value: "Tell me about yourself" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(calls.some((c) => c.cmd === "ask")).toBe(true));

    await act(async () => {
      await emit("answer-start", { id: 1, label: "Tell me about yourself" });
      await emit("answer-via", { id: 1, provider: "anthropic", label: "Anthropic (Claude)", model: "claude-haiku-5-5" });
      await emit("answer-delta", { id: 1, text: "- I build backend systems.\n- Led a team at Acme.\n```python\nde" });
      await emit("answer-delta", { id: 1, text: "f f(x):\n    return x + 1\n```\n<<SOURCES>>\n- Senior engineer at Acme" });
    });
    await waitFor(() => expect(screen.getByText(/I build backend systems/)).toBeTruthy());
    expect(screen.getByText(/Anthropic \(Claude\) · claude-haiku-5-5/)).toBeTruthy();
    expect(screen.getByText("CODE")).toBeTruthy();
    expect(screen.getByText("Senior engineer at Acme")).toBeTruthy();
    expect(screen.queryByText(/<<SOURCES>>/)).toBeNull();
  });

  it("restarts the card cleanly when the backend switches provider mid-answer", async () => {
    setup();
    render(<App />);
    await screen.findByLabelText("Answer model");
    await act(async () => {
      await emit("answer-start", { id: 3, label: "Q" });
      await emit("answer-delta", { id: 3, text: "- partial from A" });
      await emit("provider-switch", { from: "Anthropic (Claude)", to: "Groq", reason: "rate limit reached" });
      await emit("answer-reset", { id: 3 });
      await emit("answer-delta", { id: 3, text: "- full answer from B" });
    });
    await waitFor(() => expect(screen.getByText(/full answer from B/)).toBeTruthy());
    expect(screen.queryByText(/partial from A/)).toBeNull();
    expect(screen.getByText(/Switched to Groq/)).toBeTruthy();
  });

  it("shows backend errors and transcript lines", async () => {
    setup();
    render(<App />);
    await screen.findByLabelText("Answer model");
    await act(async () => {
      await emit("transcript", { text: "What is a mutex?" });
      await emit("answer-start", { id: 2, label: "What is a mutex?" });
      await emit("answer-error", { id: 2, message: "Could not get an answer. Groq: rate limit reached" });
    });
    await waitFor(() => expect(screen.getByText("What is a mutex?", { selector: "span:not(.who)" })).toBeTruthy());
    expect(screen.getByText(/rate limit reached/)).toBeTruthy();
  });

  it("What to answer? chip and Screenshot call the backend", async () => {
    setup();
    render(<App />);
    fireEvent.click(await screen.findByText("What to answer?"));
    fireEvent.click(screen.getByText("Screenshot"));
    await waitFor(() => expect(calls.some((c) => c.cmd === "quick_action")).toBe(true));
    await waitFor(() => expect(calls.some((c) => c.cmd === "screenshot_answer")).toBe(true));
  });

  it("listening is automatic: no Listen button, just a status", async () => {
    setup();
    render(<App />);
    expect(await screen.findByText("Listening to interviewer")).toBeTruthy();
    expect(screen.queryByRole("button", { name: /^Listen$/ })).toBeNull();
  });

  it("Hide collapses to a bubble; clicking the bubble expands", async () => {
    setup();
    render(<App />);
    fireEvent.click(await screen.findByText("Hide"));
    await waitFor(() => expect(calls.some((c) => c.cmd === "collapse")).toBe(true));
    await act(async () => {
      await emit("collapsed", true);
    });
    const bubble = await screen.findByRole("button", { name: "Open ORBITAL" });
    fireEvent.pointerDown(bubble, { screenX: 10, screenY: 10 });
    fireEvent.pointerUp(bubble, { screenX: 10, screenY: 10 });
    await waitFor(() => expect(calls.some((c) => c.cmd === "expand")).toBe(true));
  });

  it("the bubble shows failover notices and makes room for them", async () => {
    setup(makeState({ collapsed: true }));
    render(<App />);
    await screen.findByRole("button", { name: "Open ORBITAL" });
    await act(async () => {
      await emit("provider-switch", { from: "Anthropic (Claude)", to: "Groq", reason: "out of credit or quota" });
    });
    expect(await screen.findByText(/Switched to Groq/)).toBeTruthy();
    await waitFor(() => expect(calls.some((c) => c.cmd === "set_bubble_wide" && c.args.wide === true)).toBe(true));
  });
});
