import { afterEach, describe, expect, it, vi } from "vitest";
import { parseGlobs, pollUntil } from "./settings";

describe("parseGlobs", () => {
  it("takes one glob per line and drops blanks", () => {
    expect(parseGlobs(" *.py \n\n  Makefile\n")).toEqual(["*.py", "Makefile"]);
    expect(parseGlobs("")).toEqual([]);
  });
});

describe("pollUntil", () => {
  afterEach(() => vi.useRealTimers());

  it("stops as soon as the check says yes", async () => {
    vi.useFakeTimers();
    const check = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
    const result = pollUntil(check, 1000, 10_000);
    await vi.advanceTimersByTimeAsync(1000);
    expect(await result).toBe(true);
    expect(check).toHaveBeenCalledTimes(2);
  });

  it("gives up after the timeout and treats an error as no", async () => {
    vi.useFakeTimers();
    const check = vi.fn().mockRejectedValue(new Error("db busy"));
    const result = pollUntil(check, 1000, 3000);
    await vi.advanceTimersByTimeAsync(5000);
    expect(await result).toBe(false);
    expect(check.mock.calls.length).toBeLessThanOrEqual(4);
  });
});
