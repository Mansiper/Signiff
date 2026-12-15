import { render } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import { hunk } from "./fixtures";
import HunkDiff from "./HunkDiff.svelte";

describe("a large diff", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("has editors only near the screen", () => {
    let seen: (visible: boolean) => void = () => {};
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        constructor(
          callback: (entries: { isIntersecting: boolean }[]) => void,
          options?: { rootMargin?: string },
        ) {
          // CodeMirror has observers of its own.
          if (options?.rootMargin) seen = (isIntersecting) => callback([{ isIntersecting }]);
        }
        observe() {}
        disconnect() {}
      },
    );
    const { container } = render(HunkDiff, { hunk: hunk("h"), split: false });
    const editors = () => container.querySelectorAll(".cm-editor").length;

    expect(editors()).toBe(0);
    seen(true);
    expect(editors()).toBe(1);
    seen(false);
    expect(editors()).toBe(0);
    seen(true);
    expect(editors()).toBe(1);
  });
});
