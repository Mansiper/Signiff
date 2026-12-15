import { render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App.svelte";
import { repoName } from "./lib/reviews";

const tauri = vi.hoisted(() => ({ invoke: vi.fn(), changed: () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (_: string, handler: () => void) => {
    tauri.changed = handler;
    return Promise.resolve(() => {});
  },
}));

const review = (id: number, title: string) => ({
  id,
  repo: "C:\\code\\shop",
  source: { kind: "branch", branch: "feature/x" },
  title,
  summary: `Summary of ${title}`,
  link: null,
  agent_name: "claude-code",
  state: "unread",
  updated_at: 0,
});

describe("inbox", () => {
  beforeEach(() => {
    tauri.invoke.mockReset();
  });

  it("shows the empty state", async () => {
    tauri.invoke.mockResolvedValue([]);
    render(App);
    expect(await screen.findByText("No reviews yet")).toBeTruthy();
  });

  it("adds a tab for a new review and keeps the open one", async () => {
    tauri.invoke.mockResolvedValue([review(1, "First")]);
    render(App);
    await screen.findByText("Summary of First");

    tauri.invoke.mockResolvedValue([review(2, "Second"), review(1, "First")]);
    tauri.changed();

    await vi.waitFor(() => expect(screen.getAllByRole("tab")).toHaveLength(2));
    expect(screen.getByText("Summary of First")).toBeTruthy();
    expect(screen.queryByText("Summary of Second")).toBeNull();
  });

  it("renders agent text as text, not HTML", async () => {
    tauri.invoke.mockResolvedValue([review(1, "<img src=x>")]);
    const { container } = render(App);
    await screen.findByRole("heading", { name: "<img src=x>" });
    expect(container.querySelector("img")).toBeNull();
  });

  it("reports a load error", async () => {
    tauri.invoke.mockRejectedValue("database is locked");
    render(App);
    expect((await screen.findByRole("alert")).textContent).toContain("database is locked");
  });
});

describe("repoName", () => {
  it("shortens paths and keeps owner/name", () => {
    expect(repoName("C:\\code\\shop")).toBe("shop");
    expect(repoName("/home/me/shop")).toBe("shop");
    expect(repoName("owner/shop")).toBe("owner/shop");
  });
});
