import { describe, expect, it } from "vitest";
import { blockedShortcut, lockdown } from "./lockdown";

const key = (key: string, init: KeyboardEventInit = {}) => new KeyboardEvent("keydown", { key, ...init });

describe("lockdown", () => {
  it("blocks browser shortcuts only", () => {
    expect(blockedShortcut(key("F5"))).toBe(true);
    expect(blockedShortcut(key("r", { ctrlKey: true }))).toBe(true);
    expect(blockedShortcut(key("p", { ctrlKey: true }))).toBe(true);
    expect(blockedShortcut(key("I", { ctrlKey: true, shiftKey: true }))).toBe(true);
    expect(blockedShortcut(key("r"))).toBe(false);
    expect(blockedShortcut(key("c", { ctrlKey: true }))).toBe(false);
  });

  it("cancels the context menu except in text fields", () => {
    lockdown();
    const plain = new MouseEvent("contextmenu", { cancelable: true, bubbles: true });
    document.body.dispatchEvent(plain);
    expect(plain.defaultPrevented).toBe(true);
    const input = document.createElement("input");
    document.body.append(input);
    const inField = new MouseEvent("contextmenu", { cancelable: true, bubbles: true });
    input.dispatchEvent(inField);
    expect(inField.defaultPrevented).toBe(false);
  });
});
