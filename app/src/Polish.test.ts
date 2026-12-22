import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App.svelte";
import { file, hunk, review, revision, significant } from "./lib/fixtures";
import type { Settings } from "./lib/settings";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
}));

const settings = (extra: Partial<Settings> = {}): Settings => ({
  feedback_channels: { queue: true, copy_prompt: true, pr_comment: false, request_changes: false },
  when_app_closed: "launch",
  theme: "system" as const,
  indentation_sensitive: [],
  split_view: false,
  code_font: "",
  code_font_size: 12,
  code_ligatures: false,
  retention_days: 90,
  notifications: true,
  onboarded: true,
  ...extra,
});

function answer(replies: Record<string, unknown>) {
  const all: Record<string, unknown> = { feedback_history: [], get_settings: settings(), action_bar: bar, ...replies };
  tauri.invoke.mockImplementation((command: string, args: unknown) => {
    const reply = all[command];
    return Promise.resolve(
      structuredClone(typeof reply === "function" ? reply(args) : (reply ?? null)),
    );
  });
}

const onboarding = {
  agents: [{ agent: "claude_code", mcp: { command: "x", config: null, config_file: null }, global_file: null, snippet_installed: false }],
  snippet: "s",
  github: true,
  mcp_seen: false,
  clones: [] as [string, string][],
};
const bar = {
  actions: ["mark_reviewed", "close"],
  branch: "feature/x",
  target: "main",
  range: null,
  merge_method: "merge",
  removable_worktree: null,
  undo: null,
  history: [],
  conflict: null,
};

const calls = (command: string) => tauri.invoke.mock.calls.filter(([c]) => c === command);

beforeEach(() => tauri.invoke.mockReset());

describe("first run", () => {
  it("opens the wizard until it is finished, and then saves that", async () => {
    answer({
      list_reviews: [],
      get_settings: settings({ onboarded: false }),
      onboarding: {
        agents: [{ agent: "claude_code", mcp: { command: "claude mcp add x", config: null, config_file: null }, global_file: "~/.claude/CLAUDE.md", snippet_installed: true }],
        snippet: "## Change review",
        github: true,
        mcp_seen: true,
        clones: [["owner/name", "C:/code/name"]],
      },
    });
    render(App);
    expect(await screen.findByRole("heading", { name: "Set up Signiff" })).toBeTruthy();

    // What is already set up starts ticked and is said so.
    const claude = await screen.findByRole("checkbox", { name: /Claude Code/ });
    await vi.waitFor(() => expect((claude as HTMLInputElement).checked).toBe(true));
    expect(screen.getByText("(already set up)")).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(await screen.findByText("claude mcp add x")).toBeTruthy();
    expect(screen.getByText("An agent has already connected to Signiff on this computer.")).toBeTruthy();
    for (let i = 0; i < 3; i++) await fireEvent.click(screen.getByRole("button", { name: "Next" }));
    await fireEvent.click(screen.getByRole("button", { name: "Finish" }));

    await vi.waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(calls("save_settings")[0][1]).toMatchObject({ settings: { onboarded: true } });
    expect(await screen.findByText("No reviews yet")).toBeTruthy();
  });

  it("shows a warning icon, and no window, when startup had a problem", async () => {
    answer({ list_reviews: [], app_problems: ["Updates are off: bad config"] });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Show what went wrong" }));
    expect(await screen.findByText("Updates are off: bad config")).toBeTruthy();
  });

  it("does not show the wizard to someone who has finished it", async () => {
    answer({ list_reviews: [] });
    render(App);
    await screen.findByText("No reviews yet");
    expect(screen.queryByRole("heading", { name: "Set up Signiff" })).toBeNull();
  });

  it("tests the connection by waiting for signiff-mcp", async () => {
    answer({
      list_reviews: [],
      get_settings: settings({ onboarded: false }),
      onboarding: {
        agents: [{ agent: "codex", mcp: { command: "codex mcp add x", config: null, config_file: null }, global_file: null }],
        snippet: "s",
        github: true,
      },
      mcp_clock: 5,
      mcp_seen: true,
    });
    render(App);
    await fireEvent.click(await screen.findByRole("checkbox", { name: "Codex CLI" }));
    await fireEvent.click(screen.getByRole("button", { name: "Next" }));

    await fireEvent.click(await screen.findByRole("button", { name: "Test connection" }));

    expect(await screen.findByText(/^Connected: an agent has started Signiff/)).toBeTruthy();
    expect(calls("mcp_seen")[0][1]).toEqual({ since: 5 });
  });
});

describe("settings", () => {
  it("saves what was changed, and the globs one per line", async () => {
    answer({ list_reviews: [review(1, "First")], autostart_enabled: false, onboarding });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Settings" }));

    await fireEvent.click(await screen.findByRole("checkbox", { name: /side by side/ }));
    await fireEvent.input(screen.getByLabelText(/Code font \(name/), { target: { value: "Fira Code" } });
    await fireEvent.click(screen.getByRole("checkbox", { name: /ligatures/ }));
    await fireEvent.input(screen.getByLabelText(/Archived|older|days|Keep/i), { target: { value: "30" } });
    await fireEvent.input(screen.getAllByRole("textbox").at(-1)!, { target: { value: "*.py\n\nMakefile" } });
    await fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await vi.waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(calls("save_settings")[0][1]).toMatchObject({
      settings: { split_view: true, code_font: "Fira Code", code_ligatures: true, retention_days: 30, indentation_sensitive: ["*.py", "Makefile"] },
    });
    expect(calls("set_autostart")[0][1]).toEqual({ enabled: false });
    expect(await screen.findByText("Saved.")).toBeTruthy();
  });

  it("changes the code size with Ctrl plus and minus and saves it", async () => {
    answer({ list_reviews: [review(1, "First")] });
    render(App);
    await screen.findByRole("tab");

    await fireEvent.keyDown(window, { key: "=", ctrlKey: true });
    await fireEvent.keyDown(window, { key: "=", ctrlKey: true });
    await fireEvent.keyDown(window, { key: "-", ctrlKey: true });

    await vi.waitFor(() => expect(calls("save_settings")).toHaveLength(1));
    expect(calls("save_settings")[0][1]).toMatchObject({ settings: { code_font_size: 13 } });
  });

  it("closes the settings on Esc", async () => {
    answer({ list_reviews: [review(1, "First")], autostart_enabled: false, onboarding });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    await screen.findByRole("heading", { name: "Settings" });

    await fireEvent.keyDown(window, { key: "Escape" });

    expect(await screen.findByRole("tab")).toBeTruthy();
  });

  it("opens the about page with the project links, and closes it on Esc", async () => {
    answer({ list_reviews: [review(1, "First")] });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "About" }));

    expect(await screen.findByRole("button", { name: "Buy me a coffee" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Signiff on GitHub" })).toBeTruthy();
    await fireEvent.keyDown(window, { key: "Escape" });
    expect(await screen.findByRole("tab")).toBeTruthy();
  });

  it("changes the tab on Alt+Tab and Alt+Shift+Tab", async () => {
    answer({ list_reviews: [review(2, "Second"), review(1, "First")] });
    render(App);
    const tabs = await screen.findAllByRole("tab");
    expect(tabs[0].getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(window, { key: "Tab", altKey: true });
    expect(screen.getAllByRole("tab")[1].getAttribute("aria-selected")).toBe("true");

    await fireEvent.keyDown(window, { key: "Tab", altKey: true, shiftKey: true });
    expect(screen.getAllByRole("tab")[0].getAttribute("aria-selected")).toBe("true");
  });

  it("runs the wizard again", async () => {
    answer({ list_reviews: [], onboarding });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    await fireEvent.click(screen.getByRole("button", { name: "Run the setup wizard again" }));
    expect(await screen.findByRole("heading", { name: "Set up Signiff" })).toBeTruthy();
  });
});

describe("inbox list and archive", () => {
  const two = [
    review(1, "Older", { repo: "C:\\code\\zeta", updated_at: 10 }),
    review(2, "Newer", { repo: "C:\\code\\alpha", updated_at: 20 }),
  ];
  const titles = () =>
    screen.getAllByRole("row").slice(1).map((row) => row.textContent ?? "");

  it("sorts the list by time, repository and state", async () => {
    answer({ list_reviews: two });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "List" }));
    expect(titles()[0]).toContain("Newer");

    await fireEvent.click(screen.getByRole("button", { name: "Repository" }));
    expect(titles()[0]).toContain("alpha");
    await fireEvent.click(screen.getByRole("button", { name: "Time" }));
    expect(titles()[1]).toContain("Older");
  });

  it("opens a review from the list", async () => {
    answer({ list_reviews: two });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "List" }));
    await fireEvent.click(screen.getByText("Older"));
    expect(await screen.findByText("Summary of Older")).toBeTruthy();
    expect(screen.getAllByRole("tab")).toHaveLength(2);
  });

  it("searches the archive", async () => {
    answer({
      list_reviews: [
        review(1, "Webhook retries", { state: "merged" }),
        review(2, "Billing", { state: "merged" }),
        review(3, "Open one"),
      ],
      search_reviews: (args: { query: string }) => (args.query === "retry" ? [1] : []),
    });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Archive (2)" }));
    expect(screen.getAllByRole("tab")).toHaveLength(2);

    await fireEvent.input(screen.getByRole("searchbox"), { target: { value: "retry" } });

    await vi.waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(1));
    expect(screen.getByRole("tab").textContent).toContain("Webhook retries");

    await fireEvent.input(screen.getByRole("searchbox"), { target: { value: "nothing" } });
    expect(await screen.findByText("No review matches.")).toBeTruthy();
  });
});

describe("keyboard", () => {
  const files = [
    file("a.rs", [hunk("one", significant("First change")), hunk("two", significant("Second"))]),
  ];

  async function open() {
    answer({ list_reviews: [review(1, "Mine")], get_revision: revision(files) });
    const view = render(App);
    await screen.findByText("First change", { selector: "p" });
    return view;
  }
  const cursor = (container: HTMLElement) =>
    container.querySelector<HTMLElement>("section.cursor")?.textContent ?? "";

  it("moves between significant hunks and marks the current one viewed", async () => {
    const { container } = await open();

    await fireEvent.keyDown(window, { key: "j" });
    expect(cursor(container)).toContain("First change");
    await fireEvent.keyDown(window, { key: "j" });
    expect(cursor(container)).toContain("Second");
    await fireEvent.keyDown(window, { key: "k" });
    expect(cursor(container)).toContain("First change");

    await fireEvent.keyDown(window, { key: "v" });
    expect(calls("set_viewed")[0][1]).toMatchObject({ hunkId: "one", viewed: true });
  });

  it("ignores keys typed into a field", async () => {
    const { container } = await open();
    const field = document.createElement("textarea");
    document.body.append(field);

    await fireEvent.keyDown(field, { key: "j" });

    expect(cursor(container)).toBe("");
    field.remove();
  });

  it("goes to the next tab", async () => {
    answer({
      list_reviews: [review(2, "Second"), review(1, "First")],
      get_revision: revision(files),
    });
    render(App);
    await screen.findByText("Summary of Second");

    await fireEvent.keyDown(window, { key: "t" });

    expect(await screen.findByText("Summary of First")).toBeTruthy();
  });

  it("marks the review reviewed from the action bar", async () => {
    answer({
      list_reviews: [review(1, "Mine")],
      get_revision: revision(files),
      action_bar: bar,
      run_action: { outcome: "done", stashed: false },
    });
    render(App);
    await screen.findByText("First change", { selector: "p" });
    await screen.findByRole("button", { name: "Mark reviewed" });

    await fireEvent.keyDown(window, { key: "r" });

    await vi.waitFor(() => expect(calls("run_action")).toHaveLength(1));
  });
});

describe("updates", () => {
  it("shows the header icon for a waiting update and opens Settings from it", async () => {
    answer({
      list_reviews: [review(1, "First")],
      update_status: { enabled: true, version: "0.2.0" },
      autostart_enabled: false,
      onboarding,
    });
    render(App);

    await fireEvent.click(await screen.findByRole("button", { name: "Update to 0.2.0 on quit" }));

    expect(await screen.findByText("Signiff 0.2.0 is downloaded; it installs when you quit.")).toBeTruthy();
  });

  it("has no icon without an update, and checks from Settings", async () => {
    answer({
      list_reviews: [review(1, "First")],
      update_status: { enabled: true, version: null },
      check_updates: null,
      autostart_enabled: false,
      onboarding,
    });
    render(App);
    await screen.findByRole("tab");
    expect(screen.queryByRole("button", { name: /^Update to/ })).toBeNull();

    await fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    await fireEvent.click(await screen.findByRole("button", { name: "Check for updates" }));

    expect(await screen.findByText("Signiff is up to date.")).toBeTruthy();
    expect(calls("check_updates")).toHaveLength(1);
  });

  it("hides the button when this build has no updater", async () => {
    answer({
      list_reviews: [review(1, "First")],
      update_status: { enabled: false, version: null },
      autostart_enabled: false,
      onboarding,
    });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    await screen.findByRole("heading", { name: "Settings" });

    expect(screen.queryByRole("button", { name: "Check for updates" })).toBeNull();
  });
});
