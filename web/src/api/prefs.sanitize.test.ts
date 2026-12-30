// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installMemStorage } from "../lib/memStorage.testutil";
import {
  DEFAULT_PREFS,
  GONE_TERM_CWDS_MAX,
  MADE_PROJECTS_MAX,
  forgetGoneTermCwd,
  loadGoneTermCwds,
  loadMadeProjects,
  loadNewProjectPlace,
  loadPrefs,
  sanitizePrefs,
  saveGoneTermCwd,
  saveMadeProject,
  saveNewProjectPlace,
} from "./prefs";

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
        goneTermCwds: { cwd: "/w/a" },
        termFullscreen: ["omp"],
        newProjectPlace: 4,
        madeProjects: "/w/a",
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
    expect(p.goneTermCwds).toEqual([]);
    expect(p.termFullscreen).toEqual({});
    expect(p.newProjectPlace).toBeUndefined();
    expect(p.madeProjects).toEqual([]);
  });

  it("keeps valid values, filters list entries and drops the retired accent", () => {
    const p = sanitizePrefs({
      theme: "light",
      density: "compact",
      lastKb: "docs",
      recentKbs: ["docs", 4, "", "notes", "docs", "a", "b", "c", "d"],
      recentTermCwds: ["/a", 3, "", "/b"],
      readingDefault: { a: true, b: "no" },
      goneTermCwds: [{ cwd: "/w/a", at: 5, x: 1 }, { cwd: "/w/b" }, { cwd: "", at: 1 }, null, "/w/c"],
      termFullscreen: { omp: true, claude: "yes" },
      accent: "teal",
    });
    expect(p.theme).toBe("light");
    expect(p.density).toBe("compact");
    expect(p.lastKb).toBe("docs");
    expect(p.recentKbs).toEqual(["docs", "notes", "a", "b", "c"]);
    expect(p.recentTermCwds).toEqual(["/a", "/b"]);
    expect(p.readingDefault).toEqual({ a: true });
    expect(p.goneTermCwds).toEqual([{ cwd: "/w/a", at: 5 }]);
    expect(p.termFullscreen).toEqual({ omp: true });
    expect(p).not.toHaveProperty("accent");
  });

  it("remembers where new projects go, and the newest ones that were made, each once", () => {
    expect(loadNewProjectPlace()).toBeNull();
    saveNewProjectPlace("~/work");
    expect(loadNewProjectPlace()).toBe("~/work");
    for (let i = 0; i <= MADE_PROJECTS_MAX; i++) saveMadeProject({ cwd: `/w/${i}`, harness: "omp", at: i });
    saveMadeProject({ cwd: "/w/3", harness: "claude", at: 9 });
    expect(loadMadeProjects().map((m) => m.cwd)).toEqual(["/w/3", "/w/5", "/w/4", "/w/2", "/w/1"]);
    expect(sanitizePrefs({ madeProjects: [{ cwd: "/w/a", harness: "omp" }, null, { cwd: "/w/b", harness: "omp", at: 1, x: 2 }] }).madeProjects).toEqual([
      { cwd: "/w/b", harness: "omp", at: 1 },
    ]);
  });

  it("remembers the newest folders found gone, each once, and forgets one that is there again", () => {
    for (let i = 0; i <= GONE_TERM_CWDS_MAX; i++) saveGoneTermCwd(`/w/${i}`, i);
    saveGoneTermCwd("/w/5", 99);
    expect(loadGoneTermCwds()).toHaveLength(GONE_TERM_CWDS_MAX);
    expect(loadGoneTermCwds()[0]).toEqual({ cwd: "/w/5", at: 99 });
    expect(loadGoneTermCwds().some((g) => g.cwd === "/w/0")).toBe(false);
    forgetGoneTermCwd("/w/5");
    expect(loadGoneTermCwds().some((g) => g.cwd === "/w/5")).toBe(false);
  });
});
