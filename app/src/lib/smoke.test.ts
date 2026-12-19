import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({ invoke: (...args: unknown[]) => invoke(...args) }));

import { watchForSmokeTest } from "./smoke";

describe("smoke test", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    invoke.mockReset();
  });
  afterEach(() => vi.useRealTimers());

  it("does nothing without the flag", async () => {
    invoke.mockResolvedValue(false);
    await watchForSmokeTest(() => true);
    await vi.advanceTimersByTimeAsync(1000);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("reports once a hunk is drawn", async () => {
    invoke.mockResolvedValue(true);
    let drawn = false;
    await watchForSmokeTest(() => drawn);
    await vi.advanceTimersByTimeAsync(1000);
    expect(invoke).not.toHaveBeenCalledWith("smoke_pass");

    drawn = true;
    await vi.advanceTimersByTimeAsync(500);
    await vi.advanceTimersByTimeAsync(1000);
    expect(invoke.mock.calls.filter(([name]) => name === "smoke_pass")).toHaveLength(1);
  });
});
