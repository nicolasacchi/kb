// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BROWSER_KEY, __resetBrowserId, browserId } from "./browserId";

beforeEach(() => {
  localStorage.clear();
  __resetBrowserId();
});
afterEach(() => vi.restoreAllMocks());

describe("browserId", () => {
  it("is a plain token of its own that a reload keeps", () => {
    const id = browserId();
    expect(id).toMatch(/^[0-9a-z]{16}$/);
    __resetBrowserId();
    expect(browserId()).toBe(id);
    localStorage.clear();
    __resetBrowserId();
    expect(browserId()).not.toBe(id);
  });

  it("a damaged one is replaced", () => {
    localStorage.setItem(BROWSER_KEY, "Not a token");
    expect(browserId()).toMatch(/^[0-9a-z]{16}$/);
    expect(localStorage.getItem(BROWSER_KEY)).toBe(browserId());
  });

  it("without storage it stays the same as long as the page", () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("no storage");
    });
    expect(browserId()).toBe(browserId());
  });
});
