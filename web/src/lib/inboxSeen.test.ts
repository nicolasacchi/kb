// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { INBOX_SEEN_KEY, isNewSince, markInboxSeen, readInboxSeen } from "./inboxSeen";

const at = (updated_at: number) => ({ updated_at });

afterEach(() => {
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("new since you looked, for the inbox", () => {
  it("calls nothing new on the first visit, then what came after it", () => {
    expect(readInboxSeen()).toBeNull();
    expect(isNewSince(at(50), readInboxSeen())).toBe(false);
    markInboxSeen([at(10), at(40), at(20)]);
    expect(isNewSince(at(40), readInboxSeen())).toBe(false);
    expect(isNewSince(at(41), readInboxSeen())).toBe(true);
  });

  it("an empty inbox counts as looked at", () => {
    markInboxSeen([]);
    expect(isNewSince(at(1), readInboxSeen())).toBe(true);
  });

  it("never goes backwards when the newest row is resolved away", () => {
    markInboxSeen([at(40)]);
    markInboxSeen([at(10)]);
    expect(readInboxSeen()).toBe(40);
  });

  it("reads a broken value as never looked, and survives a throwing store", () => {
    localStorage.setItem(INBOX_SEEN_KEY, "soon");
    expect(readInboxSeen()).toBeNull();
    const boom = () => {
      throw new Error("denied");
    };
    vi.stubGlobal("localStorage", { getItem: boom, setItem: boom });
    expect(readInboxSeen()).toBeNull();
    expect(() => markInboxSeen([at(5)])).not.toThrow();
  });
});
