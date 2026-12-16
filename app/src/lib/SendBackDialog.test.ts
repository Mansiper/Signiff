import { fireEvent, render, screen } from "@testing-library/svelte";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { review } from "./fixtures";
import SendBackDialog from "./SendBackDialog.svelte";
import type { Channels, FeedbackDraft, FeedbackKind } from "./reviews";

const tauri = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: tauri.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

const both: Channels = {
  queue: true,
  copy_prompt: true,
  pr_comment: false,
  request_changes: false,
};
const comment = {
  hunk_id: "h1",
  path: "src/a.rs",
  header: "@@ -1 +1 @@",
  text: "Why a retry?",
};

const draft = (extra: Partial<FeedbackDraft> = {}): FeedbackDraft => ({
  kind: "comments",
  body: "",
  comments: [comment],
  channels: both,
  ...extra,
});

function show(reply: FeedbackDraft, kind: FeedbackKind = "comments") {
  tauri.invoke.mockImplementation((command: string) => {
    if (command === "feedback_draft") return Promise.resolve(structuredClone(reply));
    if (command === "feedback_preview") return Promise.resolve("Prompt preview");
    return Promise.resolve({ id: 7, prompt: "Prompt to copy" });
  });
  const onsent = vi.fn();
  const onclose = vi.fn();
  render(SendBackDialog, { review: review(3, "Task"), revision: 2, kind, onsent, onclose });
  return { onsent, onclose };
}

const sendCall = () => tauri.invoke.mock.calls.find(([command]) => command === "send_feedback");
const send = async () => fireEvent.click(await screen.findByRole("button", { name: "Send" }));

describe("send back dialog", () => {
  const writeText = vi.fn();

  beforeEach(() => {
    tauri.invoke.mockReset();
    writeText.mockReset();
    writeText.mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText } });
  });

  it("opens with the inline comments, the enabled channels and a preview", async () => {
    show(draft());

    const field = await screen.findByRole("textbox", { name: /Your comment on src\/a.rs/ });

    expect((field as HTMLTextAreaElement).value).toBe("Why a retry?");
    expect(screen.getAllByRole("checkbox", { checked: true })).toHaveLength(2);
    expect(await screen.findByText("Prompt preview")).toBeTruthy();
  });

  it("sends the edited comments and copies the prompt", async () => {
    const { onsent, onclose } = show(draft());
    const field = await screen.findByRole("textbox", { name: /Your comment on/ });

    await fireEvent.input(field, { target: { value: "Please add a test" } });
    await fireEvent.input(screen.getByRole("textbox", { name: "Message" }), {
      target: { value: "Thanks" },
    });
    await send();

    await vi.waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(sendCall()?.[1]).toEqual({
      reviewId: 3,
      request: {
        kind: "comments",
        revision: 2,
        body: "Thanks",
        comments: [{ ...comment, text: "Please add a test" }],
        channels: both,
        remember: false,
      },
    });
    expect(writeText).toHaveBeenCalledWith("Prompt to copy");
    expect(onsent).toHaveBeenCalled();
  });

  it("offers only the enabled channels and does not copy for the queue alone", async () => {
    const queue: Channels = {
      queue: true,
      copy_prompt: false,
      pr_comment: false,
      request_changes: false,
    };
    tauri.invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "feedback_draft"
          ? draft({ channels: queue })
          : command === "feedback_preview"
            ? "Prompt preview"
            : { id: 7, prompt: null },
      ),
    );
    const onclose = vi.fn();
    render(SendBackDialog, {
      review: review(3, "Task"),
      revision: 2,
      kind: "comments",
      onsent: vi.fn(),
      onclose,
    });
    await screen.findByRole("checkbox", { name: /Queue/ });
    expect(screen.queryByRole("checkbox", { name: /Copy a prompt/ })).toBeNull();

    await send();

    await vi.waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(writeText).not.toHaveBeenCalled();
  });

  it("cannot send without a channel", async () => {
    show(draft());
    await fireEvent.click(await screen.findByRole("checkbox", { name: /Queue/ }));
    await fireEvent.click(screen.getByRole("checkbox", { name: /Copy a prompt/ }));

    expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("remembers the channels for the repo when asked", async () => {
    const { onclose } = show(draft());
    await fireEvent.click(await screen.findByRole("checkbox", { name: /from now on/ }));

    await send();

    await vi.waitFor(() => expect(onclose).toHaveBeenCalled());
    expect(sendCall()?.[1].request.remember).toBe(true);
  });

  it("starts a conflict hand-off with the conflict text and no inline comments", async () => {
    show(draft({ kind: "conflict", body: "The merge of main stopped.", comments: [] }), "conflict");

    const message = await screen.findByRole("textbox", { name: "Message" });

    expect((message as HTMLTextAreaElement).value).toBe("The merge of main stopped.");
    expect(screen.queryByText("Inline comments")).toBeNull();
    expect(screen.getByText("Hand the conflict to the agent", { selector: "p" })).toBeTruthy();
  });

  it("stays open with the preview to copy when the clipboard refuses", async () => {
    writeText.mockRejectedValue("denied");
    const { onsent, onclose } = show(draft());

    await send();

    expect((await screen.findByRole("alert")).textContent).toContain("could not be copied");
    expect(onsent).toHaveBeenCalled();
    expect(onclose).not.toHaveBeenCalled();
    expect(screen.getByText("Prompt to copy")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("shows why sending failed and stays open", async () => {
    tauri.invoke.mockImplementation((command: string) =>
      command === "send_feedback"
        ? Promise.reject("this review is merged")
        : Promise.resolve(command === "feedback_draft" ? draft() : "Prompt preview"),
    );
    const onclose = vi.fn();
    render(SendBackDialog, {
      review: review(3, "Task"),
      revision: 2,
      kind: "comments",
      onsent: vi.fn(),
      onclose,
    });

    await send();

    expect((await screen.findByRole("alert")).textContent).toContain("this review is merged");
    expect(onclose).not.toHaveBeenCalled();
  });

  it("offers a PR comment, and a review asking for changes with it, for a pull request", async () => {
    tauri.invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "feedback_draft"
          ? draft({ channels: { ...both, queue: false, copy_prompt: false } })
          : command === "feedback_preview"
            ? "Comment preview"
            : { id: 7, prompt: null },
      ),
    );
    const onsent = vi.fn();
    render(SendBackDialog, {
      review: review(3, "Task", { source: { kind: "pr", number: 7 } }),
      revision: 2,
      kind: "comments",
      onsent,
      onclose: vi.fn(),
    });

    const send = await screen.findByRole("button", { name: "Send" });
    expect((send as HTMLButtonElement).disabled).toBe(true);
    expect(screen.queryByRole("checkbox", { name: /Also request changes/ })).toBeNull();
    await fireEvent.click(
      await screen.findByRole("checkbox", {
        name: /Comment on the pull request/,
      }),
    );
    await fireEvent.click(await screen.findByRole("checkbox", { name: /Also request changes/ }));
    await fireEvent.click(send);

    await vi.waitFor(() => expect(onsent).toHaveBeenCalled());
    expect(sendCall()?.[1]).toMatchObject({
      request: {
        channels: { queue: false, pr_comment: true, request_changes: true },
      },
    });
  });

  it("does not offer the PR comment for anything else", async () => {
    show(draft());
    await screen.findByRole("checkbox", { name: /Queue/ });
    expect(screen.queryByRole("checkbox", { name: /pull request/ })).toBeNull();
  });
});
