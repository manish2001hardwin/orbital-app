import { invoke } from "@tauri-apps/api/core";

export interface ModelInfo {
  id: string;
  label: string;
  vision: boolean;
  created: number;
}

export interface ProviderInfo {
  id: string;
  label: string;
  key_url: string;
  connected: boolean;
  models: ModelInfo[];
  chosen: string | null;
}

export interface Profile {
  resume_text: string;
  jd_text: string;
  company: string;
  role: string;
  notes: string;
}

export interface AppState {
  providers: ProviderInfo[];
  active_provider: string;
  active_model: string;
  profile: Profile;
  listening: boolean;
  stt_state: "loading" | "ready" | "error";
  stt_message: string;
  device: string | null;
  capture_error: string | null;
  collapsed: boolean;
  click_through: boolean;
  version: string;
}

export interface ShotTest {
  width: number;
  height: number;
  kb: number;
  millis: number;
  encode_ms: number;
  preview_b64: string;
}

export type QuickAction = "what_to_answer" | "shorter" | "clarify" | "follow_up" | "recap";

export const api = {
  getState: () => invoke<AppState>("get_state"),
  connectProvider: (provider: string, key: string) => invoke<ModelInfo[]>("connect_provider", { provider, key }),
  disconnectProvider: (provider: string) => invoke<void>("disconnect_provider", { provider }),
  selectModel: (provider: string, model: string) => invoke<void>("select_model", { provider, model }),
  refreshModels: () => invoke<void>("refresh_models"),
  openKeyPage: (provider: string) => invoke<void>("open_key_page", { provider }),
  saveProfile: (profile: Profile) => invoke<void>("save_profile", { profile }),
  ask: (question: string) => invoke<number>("ask", { question }),
  quickAction: (action: QuickAction) => invoke<number>("quick_action", { action }),
  screenshotAnswer: () => invoke<void>("screenshot_answer"),
  testScreenshot: () => invoke<ShotTest>("test_screenshot"),
  cancelAnswer: () => invoke<void>("cancel_answer"),
  clearConversation: () => invoke<void>("clear_conversation"),
  setListening: (on: boolean) => invoke<void>("set_listening", { on }),
  diagnostics: () => invoke<{ level: number; last_transcript: string }>("diagnostics"),
  collapse: () => invoke<void>("collapse"),
  expand: () => invoke<void>("expand"),
  setBubbleWide: (wide: boolean) => invoke<void>("set_bubble_wide", { wide }),
};
