import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import ActionBar from "./ActionBar.svelte";
import { review } from "./fixtures";
import type { ActionBarState, Conflict } from "./reviews";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const bar = (extra: Partial<ActionBarState> = {}): ActionBarState => ({
  actions: ["merge", "rebase", "mark_reviewed"],
  branch: "feature/x",
  target: "main",
  range: null,
  merge_method: "merge",
  removable_worktree: null,
  undo: null,
  history: [],
  conflict: null,
  ...extra,
});

const done = { outcome: "done", stashed: false };

/** `action_bar` answers with `state`; the other commands take the next of `outcomes`. */
function answer(state: ActionBarState, ...outcomes: unknown[]) {
  tauri.invoke.mockImplementation((command: string) =>
    Promise.resolve(command === "action_bar" ? structuredClone(state) : outcomes.shift()),
  );
}

function show(props: { old?: boolean } = {}) {
  const onchanged = vi.fn();
  const onload = vi.fn();
  const onhandoff = vi.fn();
  render(ActionBar, {
    review: review(1, "Task"),
    revision: 2,
    old: false,
    onchanged,
    onload,
    onhandoff,
    ...props,
  });
  return { onchanged, onload, onhandoff };
}

const button = (name: string) => screen.findByRole("button", { name });
const click = async (name: string) => fireEvent.click(await button(name));

const calls = () =>
  tauri.invoke.mock.calls.filter(([command]) => command !== "action_bar").map(([, args]) => args);

describe("action bar", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
  });

  it("merges only after a confirmation that names the target", async () => {
    answer(bar({ merge_method: "squash" }), done);
    const { onchanged } = show();

    await click("Merge");
    const asked = screen.getByRole("alertdialog").textContent;
    const before = calls().length;
    await click("Confirm");

    expect(asked).toContain("Merge feature/x into main using squash?");
    expect(before).toBe(0);
    await vi.waitFor(() => expect(onchanged).toHaveBeenCalled());
    expect(calls()).toEqual([
      {
        reviewId: 1,
        request: {
          action: { kind: "merge", method: "squash", remember: false, remove_worktree: false },
          revision: 2,
          target: "main",
          stash: false,
        },
      },
    ]);
  });

  it("does nothing when the confirmation is cancelled", async () => {
    answer(bar());
    show();

    await click("Rebase onto base");
    await click("Cancel");

    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(calls()).toEqual([]);
  });

  it("marks reviewed without a confirmation", async () => {
    answer(bar(), done);
    show();

    await click("Mark reviewed");

    await vi.waitFor(() => expect(calls()).toHaveLength(1));
  });

  it("lists what is dirty and stashes only when told to", async () => {
    const trees = [{ path: "C:\\code\\shop", files: [{ path: "wip.rs", status: "modified" }] }];
    answer(bar(), { outcome: "dirty", trees }, { outcome: "done", stashed: true });
    show();

    await click("Merge");
    await click("Confirm");
    await screen.findByText("modified wip.rs");
    await click("Stash and continue");

    await screen.findByText("Your uncommitted changes are in git stash.");
    expect(calls().map((args) => args.request.stash)).toEqual([false, true]);
  });

  it("offers to load the new revision when the source has moved", async () => {
    answer(bar(), { outcome: "moved" });
    const { onload, onchanged } = show();

    await click("Rebase onto base");
    await click("Confirm");
    await click("Load new revision");

    expect(onload).toHaveBeenCalled();
    expect(onchanged).not.toHaveBeenCalled();
  });

  it("undoes the last action after its own confirmation", async () => {
    const entry = {
      id: 7,
      kind: "merge" as const,
      target: "main",
      result: "done" as const,
      backup_ref: "refs/signiff/backup/1/2",
      created_at: 0,
    };
    answer(bar({ undo: entry, history: [entry] }), done);
    show();

    await click("Undo: Merge");
    const asked = screen.getByRole("alertdialog").textContent;
    await click("Confirm");

    expect(asked).toContain("Undo “Merge” on main?");
    expect(screen.getByText("refs/signiff/backup/1/2")).toBeTruthy();
    await vi.waitFor(() => expect(calls()).toEqual([{ reviewId: 1, actionId: 7, stash: false }]));
  });

  it("shows both sides of a conflict as text", async () => {
    const conflict: Conflict = {
      base_sha: "1".repeat(40),
      head_sha: "2".repeat(40),
      ours_label: "main",
      theirs_label: "feature/x",
      files: [{ path: "a.rs", binary: false, blocks: [{ ours: "<img src=x>", theirs: null }] }],
    };
    answer(bar({ conflict }));
    show();

    await screen.findByText("<img src=x>");

    expect(screen.getByText("(deleted)")).toBeTruthy();
    expect(screen.getByText("Base 1111111 · head 2222222")).toBeTruthy();
  });

  it("hands a conflict to the agent", async () => {
    const conflict: Conflict = {
      base_sha: "1".repeat(40),
      head_sha: "2".repeat(40),
      ours_label: "main",
      theirs_label: "feature/x",
      files: [],
    };
    answer(bar({ conflict }));
    const { onhandoff } = show();

    await click("Hand to agent");

    expect(onhandoff).toHaveBeenCalled();
  });

  it("does not hand a conflict over from an older revision", async () => {
    const conflict: Conflict = {
      base_sha: "1".repeat(40),
      head_sha: "2".repeat(40),
      ours_label: "main",
      theirs_label: "feature/x",
      files: [],
    };
    answer(bar({ conflict }));
    show({ old: true });

    expect((await button("Hand to agent")).hasAttribute("disabled")).toBe(true);
  });

  it("does not act on the repository from an older revision", async () => {
    answer(bar());
    show({ old: true });

    expect((await button("Merge")).hasAttribute("disabled")).toBe(true);
    expect((await button("Mark reviewed")).hasAttribute("disabled")).toBe(false);
  });
});
