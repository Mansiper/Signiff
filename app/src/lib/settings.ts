import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

export interface Channels {
  queue: boolean;
  copy_prompt: boolean;
  pr_comment: boolean;
  request_changes: boolean;
}

export type Theme = "system" | "light" | "dark" | "high_contrast";

export interface Settings {
  feedback_channels: Channels;
  when_app_closed: "launch" | "wait";
  theme: Theme;
  indentation_sensitive: string[];
  split_view: boolean;
  code_font: string;
  code_font_size: number;
  code_ligatures: boolean;
  retention_days: number;
  notifications: boolean;
  onboarded: boolean;
}

export type AgentId = "claude_code" | "codex" | "cursor" | "other";

export interface McpSetup {
  command: string | null;
  config: string | null;
  config_file: string | null;
}

export interface AgentInfo {
  agent: AgentId;
  mcp: McpSetup;
  global_file: string | null;
  snippet_installed: boolean;
}

export interface Onboarding {
  agents: AgentInfo[];
  snippet: string;
  github: boolean;
  mcp_seen: boolean;
  clones: [string, string][];
}

export type Target = { scope: "global" } | { scope: "project"; path: string };

export interface DiffLine {
  kind: "context" | "removed" | "added";
  text: string;
}

export interface Plan {
  path: string;
  exists: boolean;
  before: string;
  after: string;
  diff: DiffLine[];
}

export const getSettings = () => invoke<Settings | null>("get_settings");
export const saveSettings = (settings: Settings) => invoke<void>("save_settings", { settings });
export const getOnboarding = () => invoke<Onboarding>("onboarding");
export const planSnippet = (agent: AgentId, target: Target, snippet: string | null) =>
  invoke<Plan>("plan_snippet", { agent, target, snippet });
export const applySnippet = (plan: Plan) =>
  invoke<void>("apply_snippet", { path: plan.path, before: plan.before, after: plan.after });
export const mcpClock = () => invoke<number>("mcp_clock");
export const mcpSeen = (since: number) => invoke<boolean>("mcp_seen", { since });
export const storeGithubToken = (token: string) => invoke<void>("store_github_token", { token });
export const registerClone = (name: string, path: string) =>
  invoke<void>("register_clone", { name, path });
export interface UpdateStatus {
  enabled: boolean;
  version: string | null;
}
export const updateStatus = () => invoke<UpdateStatus>("update_status");
export const checkUpdates = () => invoke<string | null>("check_updates");
export const onUpdateAvailable = (handler: (version: string) => void) =>
  listen<string>("update-available", (event) => handler(event.payload));
export const appProblems = () => invoke<string[]>("app_problems");
export const searchReviews = (query: string) => invoke<number[]>("search_reviews", { query });
export const autostartEnabled = () => invoke<boolean>("autostart_enabled");
export const setAutostart = (enabled: boolean) => invoke<void>("set_autostart", { enabled });

/** Globs of a textarea: one per line, blanks dropped. */
export const parseGlobs = (text: string) =>
  text
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

/**
 * Asks `check` every `every` ms until it says yes (true) or `timeout` ms pass (false).
 * A failing check counts as no.
 */
export async function pollUntil(
  check: () => Promise<boolean>,
  every: number,
  timeout: number,
): Promise<boolean> {
  for (let waited = 0; waited <= timeout; waited += every) {
    if (await check().catch(() => false)) return true;
    await new Promise((resolve) => setTimeout(resolve, every));
  }
  return false;
}
