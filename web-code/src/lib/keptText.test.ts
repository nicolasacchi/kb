// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { readKept, writeKept } from "./keptText";

afterEach(() => {
  vi.restoreAllMocks();
  sessionStorage.clear();
});

describe("kept text", () => {
  it("comes back under its own key and is gone once it was sent", () => {
    writeKept("reply:1", "half a thought");
    expect(readKept("reply:1")).toBe("half a thought");
    expect(readKept("reply:2")).toBe("");
    writeKept("reply:1", "");
    expect(readKept("reply:1")).toBe("");
    expect(sessionStorage.length).toBe(0);
  });

  it("does not throw when storage is blocked", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    expect(() => writeKept("reply:1", "text")).not.toThrow();
  });
});
