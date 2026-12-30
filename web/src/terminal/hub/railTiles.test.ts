// LISTMARKS - the mini rail's tiles: which ended terminals keep one, the two letters and the project's hue.
import { describe, expect, it } from "vitest";
import { PROV_HUES } from "@kb/ui/themes/derive";
import { STARTING_TITLE } from "./autoName";
import { TILE_HUES, projectHue, splitEnded, tileLetters, type TileRow, type TileText } from "./railTiles";
import { fixtureTerms, ordered } from "./switchTestKit";

const NONE: ReadonlyMap<string, TileText> = new Map();

function tile(id: string, title: string, o: Partial<Pick<TileRow, "titleSource" | "project">> & { started?: number } = {}): TileRow {
  return { title, titleSource: o.titleSource ?? "native", project: o.project ?? "shop", term: { id, started_unix: o.started ?? 1 } };
}
const letters = (rows: TileRow[], was = NONE): Record<string, string> =>
  Object.fromEntries([...tileLetters(rows, was)].map(([id, t]) => [id, t.letters]));
const one = (title: string, o?: Parameters<typeof tile>[2]): string => letters([tile("x", title, o)]).x;

describe("tileLetters: one terminal", () => {
  it.each([
    ["Fix login page", "FL"],
    ["fix the login", "FL"],
    ["Deploy", "DE"],
    ["936 review", "9R"],
    ["Release v2", "RV"],
    ["«Überblick» … schreiben", "ÜS"],
    ["don't panic", "DP"],
    ["\u{1F41B} BUG: broken cart", "BC"],
    ["\u{1F41B} KB-12: wire the rail", "WR"],
    ["KB-12: wire the rail", "WR"],
    ["KB-12: \u2026", "K1"],
    ["the", "TH"],
    ["X", "X"],
  ])("%s is %s", (title, want) => {
    expect(one(title)).toBe(want);
  });

  it("noise gives no letter: with no name of its own a terminal takes its project's", () => {
    expect(one(STARTING_TITLE, { titleSource: "fallback" })).toBe("SH");
    expect(one(STARTING_TITLE, { titleSource: "memory" })).toBe("SH");
    expect(one("…")).toBe("SH");
    // The made-up name "shop, omp, 14:32" would read "SO" for every terminal of the project.
    expect(one("shop, omp, 14:32", { titleSource: "fallback" })).toBe("SH");
    expect(one("…", { project: "" })).toBe("X");
  });

  it("reads the same whatever program is in the terminal", () => {
    for (const titleSource of ["label", "native", "osc", "derived", "memory"] as const) {
      expect(one("Fix login", { titleSource })).toBe("FL");
    }
  });
});

describe("tileLetters: several terminals", () => {
  it("twins differ: by a later word when there is one, else by a number", () => {
    expect(letters([tile("a", "Fix login page", { started: 1 }), tile("b", "Fix login form", { started: 2 })])).toEqual({ a: "FL", b: "FF" });
    expect(letters([1, 2, 3].map((n) => tile(`t${n}`, "Fix login", { started: n })))).toEqual({ t1: "FL", t2: "F2", t3: "F3" });
  });

  it("the cards of one project differ by what they are about, not by their number", () => {
    const rows = ["wire the rail", "fix login", "write docs"].map((t, i) => tile(`t${i}`, `\u{1F527} KB-1${i}: ${t}`, { started: i }));
    expect(letters(rows)).toEqual({ t0: "WR", t1: "FL", t2: "WD" });
  });

  it("no two of a hundred terminals with one name are the same", () => {
    const rows = Array.from({ length: 100 }, (_, i) => tile(`t${i}`, "Fix login", { started: i }));
    const all = Object.values(letters(rows));
    expect(new Set(all).size).toBe(100);
    for (const l of all) expect(l).toHaveLength(2);
  });

  it("the order of the rows does not matter", () => {
    const rows = [tile("a", "Fix login", { started: 5 }), tile("b", "Fix login", { started: 5 }), tile("c", "Find leak", { started: 1 })];
    expect(letters([...rows].reverse())).toEqual(letters(rows));
    expect(letters(rows)).toEqual({ c: "FL", a: "F2", b: "F3" });
  });

  it("a terminal keeps its letters when another one comes or goes, and takes new ones with a new name", () => {
    const a = tile("a", "Fix login", { started: 1 });
    const b = tile("b", "Fix login", { started: 2 });
    const both = tileLetters([a, b], NONE);
    expect(letters([b], both)).toEqual({ b: "F2" });
    expect(letters([tile("c", "Fix login", { started: 0 }), b, a], both)).toEqual({ a: "FL", b: "F2", c: "F3" });
    expect(letters([a, tile("b", "Write docs", { started: 2 })], both)).toEqual({ a: "FL", b: "WD" });
  });
});

describe("projectHue", () => {
  it("is one of the hues every theme has, always the same for a project", () => {
    expect(TILE_HUES).toBe(PROV_HUES);
    const hues = Array.from({ length: 200 }, (_, i) => projectHue(`p${i}`));
    for (const h of hues) expect(h).toMatch(/^var\(--prov-hue-[0-7]\)$/);
    expect(new Set(hues).size).toBe(TILE_HUES);
    expect(projectHue("shop")).toBe(projectHue("shop"));
  });
});

describe("splitEnded", () => {
  const ended = ordered(fixtureTerms().map((t) => ({ ...t, pane_dead: true })));
  const ids = (keep: Partial<Parameters<typeof splitEnded>[1]>): [string[], number] => {
    const { kept, folded } = splitEnded(ended, { currentId: null, besideId: null, held: [], ...keep });
    return [kept.map((r) => r.term.id).sort(), folded];
  };

  it("folds every ended terminal but the current one, the one beside it and those this tab holds", () => {
    expect(ids({})).toEqual([[], 5]);
    expect(ids({ currentId: "a" })).toEqual([["a"], 4]);
    expect(ids({ currentId: "a", besideId: "b", held: ["a", "c", "gone"] })).toEqual([["a", "b", "c"], 2]);
  });
});
