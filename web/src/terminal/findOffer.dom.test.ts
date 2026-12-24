// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FIND_OFFER_MS, offerFind, takeFind } from "./findOffer";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  vi.runAllTimers();
  vi.useRealTimers();
});

describe("the text a search hands to a terminal's Find", () => {
  it("is for the terminal it names, and is taken once", () => {
    offerFind("a", "needle");
    expect(takeFind("b")).toBeNull();
    expect(takeFind("a")).toBe("needle");
    expect(takeFind("a")).toBeNull();
  });

  it("a later one replaces it, with its own time", () => {
    offerFind("a", "old");
    vi.advanceTimersByTime(FIND_OFFER_MS - 1);
    offerFind("a", "new");
    vi.advanceTimersByTime(FIND_OFFER_MS - 1);
    expect(takeFind("a")).toBe("new");
  });

  it("is forgotten when the terminal does not open", () => {
    offerFind("a", "needle");
    vi.advanceTimersByTime(FIND_OFFER_MS);
    expect(takeFind("a")).toBeNull();
  });
});
