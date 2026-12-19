import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import SnippetWriter from "./SnippetWriter.svelte";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));

const plan = {
  path: "/repo/AGENTS.md",
  exists: true,
  before: "# Mine\n",
  after: "# Mine\n\n<!-- signiff:start -->\nsnippet\n<!-- signiff:end -->\n",
  diff: [
    { kind: "context", text: "# Mine" },
    { kind: "added", text: "" },
    { kind: "added", text: "<!-- signiff:start -->" },
    { kind: "added", text: "snippet" },
    { kind: "added", text: "<!-- signiff:end -->" },
  ],
};
const agents = [{ agent: "codex" as const, global_file: null, snippet_installed: false }];
const calls = (command: string) => tauri.invoke.mock.calls.filter(([c]) => c === command);

describe("snippet writer", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
    tauri.invoke.mockResolvedValue(plan);
  });

  it("shows the diff first and writes only after confirmation", async () => {
    render(SnippetWriter, { agents, snippet: "snippet", projectOnly: true });
    await fireEvent.input(screen.getByRole("textbox", { name: "Path of the project" }), {
      target: { value: "/repo" },
    });

    await fireEvent.click(screen.getByRole("button", { name: "Show changes" }));

    expect(await screen.findByText(/signiff:start/)).toBeTruthy();
    expect(calls("plan_snippet")[0][1]).toEqual({
      agent: "codex",
      target: { scope: "project", path: "/repo" },
      snippet: "snippet",
    });
    expect(calls("apply_snippet")).toHaveLength(0);

    await fireEvent.click(screen.getByRole("button", { name: "Write to /repo/AGENTS.md" }));

    expect(calls("apply_snippet")[0][1]).toEqual({
      path: plan.path,
      before: plan.before,
      after: plan.after,
    });
    expect(await screen.findByText("Written to /repo/AGENTS.md.")).toBeTruthy();
  });

  it("confirms a removal with a button that says so", async () => {
    render(SnippetWriter, { agents, snippet: "snippet", projectOnly: true });
    await fireEvent.input(screen.getByRole("textbox", { name: "Path of the project" }), {
      target: { value: "/repo" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Show removal" }));
    expect(await screen.findByRole("button", { name: "Remove from /repo/AGENTS.md" })).toBeTruthy();
  });

  it("drops a diff when the text changes, so only what was shown is written", async () => {
    render(SnippetWriter, { agents, snippet: "snippet", projectOnly: true });
    await fireEvent.input(screen.getByRole("textbox", { name: "Path of the project" }), {
      target: { value: "/repo" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Show changes" }));
    await screen.findByText(/signiff:start/);

    await fireEvent.input(screen.getByRole("textbox", { name: "Instruction snippet" }), {
      target: { value: "edited" },
    });

    expect(screen.queryByRole("button", { name: /Write to/ })).toBeNull();
  });

  it("says so when there is nothing to change, and shows a refused file", async () => {
    tauri.invoke.mockResolvedValueOnce({ ...plan, after: plan.before, diff: [] });
    render(SnippetWriter, { agents, snippet: "snippet", projectOnly: true });
    await fireEvent.input(screen.getByRole("textbox", { name: "Path of the project" }), {
      target: { value: "/repo" },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Show changes" }));
    expect(await screen.findByText(/already has exactly this block/)).toBeTruthy();

    tauri.invoke.mockRejectedValueOnce("the file has a start marker without its end");
    await fireEvent.click(screen.getByRole("button", { name: "Show changes" }));
    expect((await screen.findByRole("alert")).textContent).toContain("without its end");
  });
});
