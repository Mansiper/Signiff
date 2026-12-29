import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App.svelte";
import { file, hunk, refactor, review, revision, significant } from "./lib/fixtures";
import { repoName } from "./lib/reviews";

const tauri = vi.hoisted(() => ({
  invoke: vi.fn(),
  changed: () => {},
  openReview: (_: { payload: number }) => {},
}));
const opener = vi.hoisted(() => ({ openUrl: vi.fn() }));
vi.mock("@tauri-apps/plugin-opener", () => opener);
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (event: string, handler: (event?: { payload: number }) => void) => {
    if (event === "reviews-changed") tauri.changed = handler;
    if (event === "open-review") tauri.openReview = handler;
    return Promise.resolve(() => {});
  },
}));

/** Answers each command from `replies`. */
function answer(replies: Record<string, unknown>) {
  const all: Record<string, unknown> = { feedback_history: [], ...replies };
  tauri.invoke.mockImplementation((command: string) =>
    Promise.resolve(structuredClone(all[command] ?? null)),
  );
}

describe("inbox", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
  });

  it("shows the empty state", async () => {
    answer({ list_reviews: [] });
    render(App);
    expect(await screen.findByText("No reviews yet")).toBeTruthy();
  });

  it("adds a tab for a new review and keeps the open one", async () => {
    answer({ list_reviews: [review(1, "First")] });
    render(App);
    await screen.findByText("Summary of First");

    answer({ list_reviews: [review(2, "Second"), review(1, "First")] });
    tauri.changed();

    await vi.waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
    expect(screen.getByText("Summary of First")).toBeTruthy();
    expect(screen.queryByText("Summary of Second")).toBeNull();
  });

  it("opens the review whose notification was clicked", async () => {
    answer({ list_reviews: [review(2, "Second"), review(1, "First")] });
    render(App);
    await screen.findByText("Summary of Second");

    tauri.openReview({ payload: 1 });

    expect(await screen.findByText("Summary of First")).toBeTruthy();
    await vi.waitFor(() =>
      expect(tauri.invoke).toHaveBeenCalledWith("mark_opened", { reviewId: 1 }),
    );
  });

  it("shows source, state and progress on the tab, and reads it when clicked", async () => {
    answer({ list_reviews: [review(1, "First", { significant: 12, viewed: 7 })] });
    render(App);
    const tab = await screen.findByRole("tab");

    expect(tab.textContent).toContain("7/12");
    expect(screen.getAllByText("branch").length).toBeGreaterThan(0);
    expect(screen.getAllByText("unread").length).toBeGreaterThan(0);
    await fireEvent.click(tab);

    expect(tauri.invoke).toHaveBeenCalledWith("mark_opened", { reviewId: 1 });
  });

  it("closes a tab by marking the review reviewed", async () => {
    answer({ list_reviews: [review(2, "Second"), review(1, "First")] });
    render(App);
    await screen.findAllByRole("tab");

    await fireEvent.click(screen.getByRole("button", { name: "Close tab: Second" }));

    expect(tauri.invoke).toHaveBeenCalledWith("run_action", {
      reviewId: 2,
      request: expect.objectContaining({ action: { kind: "mark_reviewed" } }),
    });
  });

  it("deletes a review from the list after a second click", async () => {
    answer({ list_reviews: [review(2, "Second"), review(1, "First")] });
    render(App);
    await fireEvent.click(await screen.findByRole("button", { name: "List" }));

    await fireEvent.click((await screen.findAllByRole("button", { name: "Delete" }))[0]);
    expect(tauri.invoke).not.toHaveBeenCalledWith("delete_review", expect.anything());
    await fireEvent.click(await screen.findByRole("button", { name: "Yes, delete" }));

    expect(tauri.invoke).toHaveBeenCalledWith("delete_review", { reviewId: 2 });
  });

  it("moves finished tabs to the archive", async () => {
    answer({ list_reviews: [review(2, "Done", { state: "merged" }), review(1, "Open")] });
    render(App);
    await screen.findByText("Summary of Open");
    expect(screen.getAllByRole("tab")).toHaveLength(1);

    await fireEvent.click(screen.getByRole("button", { name: "Archive (1)" }));

    expect(await screen.findByText("Summary of Done")).toBeTruthy();
    expect(screen.getAllByRole("tab")).toHaveLength(1);
  });

  it("renders agent text as text, not HTML", async () => {
    const annotation = significant("<img src=x>");
    answer({
      list_reviews: [review(1, "<img src=y>")],
      get_revision: revision([file("a.rs", [hunk("h", annotation)])]),
    });
    const { container } = render(App);
    await screen.findByText("<img src=x>", { selector: "p" });
    expect(screen.getByRole("heading", { name: "<img src=y>" })).toBeTruthy();
    expect(container.querySelector("img:not(.cm-widgetBuffer)")).toBeNull();
  });

  it("opens web links in the browser, and nothing else", async () => {
    const link = "https://example.com/issue/42";
    answer({ list_reviews: [review(2, "Web", { link })] });
    const web = render(App);
    await fireEvent.click(await screen.findByRole("button", { name: link }));
    expect(opener.openUrl).toHaveBeenCalledWith(link);
    web.unmount();

    answer({ list_reviews: [review(3, "File", { link: "file:///c:/tool.exe" })] });
    render(App);
    await screen.findByText("file:///c:/tool.exe");
    expect(screen.queryByRole("button", { name: /tool/ })).toBeNull();
  });

  it("reports a load error", async () => {
    tauri.invoke.mockRejectedValue("database is locked");
    render(App);
    expect((await screen.findByRole("alert")).textContent).toContain("database is locked");
  });
});

describe("review", () => {
  const files = [
    file("src/a.rs", [hunk("s", significant("Retries delivery")), hunk("u")]),
    file("src/b.rs", [hunk("r", refactor("Renamed send"))]),
    file("Cargo.lock", [hunk("l")], { noise: "lock" }),
  ];

  beforeEach(() => {
    tauri.invoke.mockReset();
    localStorage.clear();
  });

  async function open(id: number, extra = {}, replies = {}) {
    answer({
      list_reviews: [review(id, "First")],
      get_revision: revision(files, extra),
      ...replies,
    });
    const view = render(App);
    await screen.findByText("Retries delivery", { selector: "p" });
    return view;
  }

  it("explains hunks, labels unexplained ones and collapses the rest", async () => {
    const { container } = await open(10);

    expect(screen.getByText("The provider drops calls")).toBeTruthy();
    expect(screen.getByText("no explanation")).toBeTruthy();
    expect(screen.getByText("lock file")).toBeTruthy();
    expect(container.querySelectorAll(".cm-editor")).toHaveLength(2);

    await fireEvent.click(screen.getByRole("button", { name: /Renamed send/ }));

    expect(container.querySelectorAll(".cm-editor")).toHaveLength(3);
  });

  it("shows both sides in the split view", async () => {
    const { container } = await open(11);

    await fireEvent.click(screen.getByRole("button", { name: "Split" }));

    await vi.waitFor(() => expect(container.querySelector(".cm-mergeView")).toBeTruthy());
    expect(container.textContent).toContain("old s");
    expect(container.textContent).toContain("new s");
  });

  it("starts with the reading order when there is one", async () => {
    const step = { title: "New entity", files: ["src/b.rs"], hunk_ids: [] };

    await open(12, { reading_order: [step] });

    expect(screen.getByRole("button", { name: "Reading order" }).ariaPressed).toBe("true");
    expect(screen.getByRole("heading", { level: 3, name: /1\s*New entity/ })).toBeTruthy();
    await fireEvent.click(screen.getByRole("button", { name: "Directory tree" }));
    expect(screen.queryByRole("heading", { level: 3 })).toBeNull();
  });

  it("reads one step at a time when By steps is chosen", async () => {
    const steps = [
      { title: "First", files: ["src/b.rs"], hunk_ids: [] },
      { title: "Second", files: ["src/a.rs"], hunk_ids: [] },
    ];
    await open(15, { reading_order: steps });

    await fireEvent.click(screen.getByRole("button", { name: "By steps" }));
    expect(screen.getByText("Step 1 of 3")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Previous" }) as HTMLButtonElement).disabled).toBe(true);

    await fireEvent.click(screen.getByRole("button", { name: "Next step" }));
    expect(screen.getByText("Step 2 of 3")).toBeTruthy();

    await fireEvent.click(screen.getByRole("button", { name: "Full" }));
    expect(screen.queryByText("Step 2 of 3")).toBeNull();
  });

  it("shows only one kind of hunk on Alt+click, and all again on a second one", async () => {
    await open(16);
    const refactor = screen.getByRole("button", { name: /^Refactor/ });
    const significant = screen.getByRole("button", { name: /^Significant/ });

    await fireEvent.click(refactor, { altKey: true });
    expect(refactor.ariaPressed).toBe("true");
    expect(significant.ariaPressed).toBe("false");

    await fireEvent.click(refactor, { altKey: true });
    expect(significant.ariaPressed).toBe("true");
  });

  it("saves a viewed mark and counts it", async () => {
    await open(13);

    await fireEvent.click(screen.getAllByRole("checkbox", { name: "Viewed" })[0]);

    expect(tauri.invoke).toHaveBeenCalledWith("set_viewed", {
      reviewId: 13,
      number: 1,
      hunkId: "s",
      viewed: true,
    });
    expect(screen.getByText("1 / 1 significant viewed")).toBeTruthy();
    // Refreshing the tab's progress must not reload the diff under the user.
    await vi.waitFor(() =>
      expect(tauri.invoke.mock.calls.filter(([c]) => c === "list_reviews")).toHaveLength(2),
    );
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(tauri.invoke.mock.calls.filter(([c]) => c === "get_revision")).toHaveLength(1);
  });

  it("saves an inline comment and counts it on the send-back button", async () => {
    await open(15);
    expect(screen.getByRole("button", { name: "Send back to agent" })).toBeTruthy();

    await fireEvent.click(screen.getAllByRole("button", { name: "Comment" })[0]);
    await fireEvent.input(screen.getByRole("textbox", { name: /Your comment on/ }), {
      target: { value: " Why a retry? " },
    });
    await fireEvent.click(screen.getByRole("button", { name: "Save comment" }));

    expect(tauri.invoke).toHaveBeenCalledWith("set_comment", {
      reviewId: 15,
      number: 1,
      hunkId: "s",
      text: "Why a retry?",
    });
    expect(await screen.findByText("Why a retry?")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Send back to agent (1)" })).toBeTruthy();
  });

  it("shows more lines above a hunk", async () => {
    const lines = Array.from({ length: 12 }, (_, i) => `line ${i + 1}`);
    const middle = { ...hunk("s", significant()), new_start: 5, old_start: 5, text: "-old\n+line 5\n" };
    answer({
      list_reviews: [review(17, "First")],
      get_revision: revision([file("src/a.rs", [middle])]),
      file_lines: { lines, total: 12 },
    });
    render(App);

    await fireEvent.click(await screen.findByRole("button", { name: /Show 4 more lines above/ }));

    expect(tauri.invoke).toHaveBeenCalledWith(
      "file_lines",
      expect.objectContaining({ reviewId: 17, number: 1, path: "src/a.rs", from: 1, to: 4 }),
    );
    expect(screen.queryByRole("button", { name: /lines above/ })).toBeNull();
    expect(screen.getByRole("button", { name: /Show 7 more lines below/ })).toBeTruthy();
  });

  it("offers no lines below a hunk that ends the file", async () => {
    const last = { ...hunk("s", significant()), new_start: 12, old_start: 12, text: "-old\n+line 12\n" };
    answer({
      list_reviews: [review(18, "First")],
      get_revision: revision([file("src/a.rs", [last])]),
      file_lines: { lines: [], total: 12 },
    });
    render(App);

    await screen.findByRole("button", { name: /Show 11 more lines above/ });
    expect(screen.queryByRole("button", { name: /lines below/ })).toBeNull();
  });

  it("collapses and expands the changes of a hunk", async () => {
    answer({
      list_reviews: [review(30, "First")],
      get_revision: revision([file("src/a.rs", [hunk("s", significant())])]),
    });
    const { container } = render(App);

    await fireEvent.click(await screen.findByRole("button", { name: "Collapse" }));
    const collapsed = container.querySelector(".diff");
    await fireEvent.click(screen.getByRole("button", { name: "Expand" }));

    expect(collapsed).toBeNull();
    expect(container.querySelector(".diff")).not.toBeNull();
  });

  it("shows a big file in part until asked for all of it", async () => {
    const text = Array.from({ length: 500 }, (_, i) => `+line ${i + 1}\n`).join("");
    const big = { ...hunk("s", significant()), new_lines: 500, text };
    answer({
      list_reviews: [review(31, "First")],
      get_revision: revision([file("src/a.rs", [big])]),
    });
    render(App);

    const button = await screen.findByRole("button", { name: /300 lines hidden/ });
    await fireEvent.click(button);

    expect(screen.queryByRole("button", { name: /lines hidden/ })).toBeNull();
  });

  it("shows the whole review pane on the window until Esc or Back", async () => {
    answer({
      list_reviews: [review(19, "First")],
      get_revision: revision([file("src/a.rs", [hunk("s", significant("Only this"))])]),
    });
    const { container } = render(App);
    const pane = async () => {
      await screen.findByText("Only this");
      return container.querySelector(".diffs")!;
    };
    await fireEvent.click(await screen.findByRole("button", { name: "Full screen" }));
    expect((await pane()).classList.contains("fullscreen")).toBe(true);

    await fireEvent.keyDown(window, { key: "Escape" });
    expect((await pane()).classList.contains("fullscreen")).toBe(false);

    await fireEvent.keyDown(window, { key: "f" });
    expect((await pane()).classList.contains("fullscreen")).toBe(true);
    await fireEvent.click(screen.getByRole("button", { name: "Back to review" }));
    expect((await pane()).classList.contains("fullscreen")).toBe(false);
  });

  it("removes an inline comment", async () => {
    const commented = [file("src/a.rs", [{ ...hunk("s", significant()), comment: "Check this" }])];
    answer({ list_reviews: [review(16, "First")], get_revision: revision(commented) });
    render(App);
    await screen.findByText("Check this");

    await fireEvent.click(screen.getByRole("button", { name: "Remove comment" }));

    expect(tauri.invoke).toHaveBeenCalledWith("set_comment", {
      reviewId: 16,
      number: 1,
      hunkId: "s",
      text: null,
    });
    expect(screen.queryByText("Check this")).toBeNull();
  });

  it("offers the changes of a moved branch", async () => {
    const changed = [file("src/c.rs", [hunk("c")])];
    await open(14, {}, { new_version: "b".repeat(40), get_changes: changed });
    expect(screen.getByRole("status").textContent).toContain("New version available");

    await fireEvent.click(screen.getByRole("button", { name: "Show changes" }));

    expect(await screen.findByText("Changes since revision 1")).toBeTruthy();
    expect(screen.getByRole("heading", { name: /src\/c\.rs/ })).toBeTruthy();
    expect(screen.queryByText("no explanation")).toBeNull();
  });
});

describe("repoName", () => {
  it("shortens paths and keeps owner/name", () => {
    expect(repoName("C:\\code\\shop")).toBe("shop");
    expect(repoName("/home/me/shop")).toBe("shop");
    expect(repoName("owner/shop")).toBe("owner/shop");
  });
});
