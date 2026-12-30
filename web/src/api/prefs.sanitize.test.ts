// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installMemStorage } from "../lib/memStorage.testutil";
import { DEFAULT_PREFS, loadPrefs, sanitizePrefs } from "./prefs";

// BPH-A1: a persisted value of the wrong type must degrade to the default, never crash a
// consumer on every reload.
describe("sanitizePrefs / loadPrefs with hostile localStorage", () => {
  beforeEach(() => {
    installMemStorage();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("corrupt JSON, non-objects and arrays all give the defaults", () => {
    for (const raw of ["{not json", "null", "42", '"str"', "[1,2]", "true"]) {
      localStorage.setItem("kb:prefs", raw);
      expect(loadPrefs()).toEqual(DEFAULT_PREFS);
    }
  });

  it("each wrong-typed field falls back on its own and valid siblings survive", () => {
    localStorage.setItem(
      "kb:prefs",
      JSON.stringify({
        theme: 7,
        density: { x: 1 },
        themeFamily: ["a"],
        lastKb: 5,
        recentKbs: { notes: true },
        home: "nowhere",
        lastSessionsView: null,
        hideSessionsTrivial: "yes",
        pinchZoom: false,
        ebookToKindle: "yes",
        readingDefault: "pages",
        lastTermHarness: 3,
        recentTermCwds: "/tmp",
      }),
    );
    const p = loadPrefs();
    expect(p.theme).toBe("dark");
    expect(p.density).toBe("comfy");
    expect(p.themeFamily).toBe("kb-classic");
    expect(p.lastKb).toBeNull();
    expect(p.recentKbs).toEqual([]);
    expect(p.home).toBe("grid");
    expect(p.lastSessionsView).toBe("list");
    expect(p.hideSessionsTrivial).toBe(false);
    expect(p.pinchZoom).toBe(false);
    expect(p.ebookToKindle).toBe(false);
    expect(p.readingDefault).toEqual({});
    expect(p.lastTermHarness).toBeUndefined();
    expect(p.recentTermCwds).toEqual([]);
  });

  it("keeps valid values, filters list entries and drops the retired accent", () => {
    const p = sanitizePrefs({
      theme: "light",
      density: "compact",
      lastKb: "docs",
      recentKbs: ["docs", 4, "", "notes", "docs", "a", "b", "c", "d"],
      recentTermCwds: ["/a", 3, "", "/b"],
      readingDefault: { a: true, b: "no" },
      accent: "teal",
    });
    expect(p.theme).toBe("light");
    expect(p.density).toBe("compact");
    expect(p.lastKb).toBe("docs");
    expect(p.recentKbs).toEqual(["docs", "notes", "a", "b", "c"]);
    expect(p.recentTermCwds).toEqual(["/a", "/b"]);
    expect(p.readingDefault).toEqual({ a: true });
    expect(p).not.toHaveProperty("accent");
  });
});
