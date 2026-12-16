import { render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import FeedbackHistory from "./FeedbackHistory.svelte";
import { review } from "./fixtures";
import type { FeedbackEntry } from "./reviews";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const entry = (id: number, extra: Partial<FeedbackEntry> = {}): FeedbackEntry => ({
  id,
  kind: "comments",
  body: "Please add a test",
  comments: [{ hunk_id: "h", path: "src/a.rs", header: "@@ -1 +1 @@", text: "Why a retry?" }],
  channels: { queue: true, copy_prompt: false, pr_comment: false, request_changes: false },
  state: "pending",
  revision: 2,
  note: null,
  created_at: 0,
  delivered_at: null,
  handled_at: null,
  ...extra,
});

describe("feedback history", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
  });

  it("shows nothing before any feedback was sent", async () => {
    tauri.invoke.mockResolvedValue([]);
    const { container } = render(FeedbackHistory, { review: review(1, "Task") });

    await vi.waitFor(() => expect(tauri.invoke).toHaveBeenCalled());

    expect(container.querySelector("details")).toBeNull();
  });

  it("shows the state, the comments and the agent's note as text", async () => {
    tauri.invoke.mockResolvedValue([
      entry(2, { state: "handled", note: "<b>Added</b> a test" }),
      entry(1, { state: "pending", kind: "conflict", comments: [], body: "Fix the conflict" }),
    ]);
    const { container } = render(FeedbackHistory, { review: review(1, "Task") });

    expect(await screen.findByText("Feedback (2)")).toBeTruthy();

    expect(screen.getByText("handled")).toBeTruthy();
    expect(screen.getByText("pending")).toBeTruthy();
    expect(screen.getByText(/Why a retry\?/)).toBeTruthy();
    expect(screen.getByText(/<b>Added<\/b> a test/)).toBeTruthy();
    expect(container.querySelector("b")).toBeNull();
  });

  it("loads again when the feedback changed", async () => {
    tauri.invoke.mockResolvedValue([entry(1)]);
    const { rerender } = render(FeedbackHistory, { review: review(1, "Task") });
    await screen.findByText("pending");

    tauri.invoke.mockResolvedValue([entry(1, { state: "handled" })]);
    await rerender({ review: review(1, "Task", { feedback_events: 2 }) });

    expect(await screen.findByText("handled")).toBeTruthy();
  });
});
