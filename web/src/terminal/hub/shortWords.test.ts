import { afterEach, describe, expect, it } from "vitest";
import { STARTING_TITLE } from "./autoName";
import { WORD_EM, __resetShortWords, pickWords, shortWords, wordEm, type ShortWord, type WordRow } from "./shortWords";

const NONE: ReadonlyMap<string, ShortWord> = new Map();
function row(id: string, title: string, o: Partial<Pick<WordRow, "titleSource" | "project">> & { started?: number; harness?: string } = {}): WordRow {
  return {
    title,
    titleSource: o.titleSource ?? "native",
    project: o.project ?? "shop",
    term: { id, started_unix: o.started ?? 1, harness: o.harness ?? "claude" },
  };
}
const words = (rows: WordRow[], was = NONE): Record<string, string> => Object.fromEntries([...pickWords(rows, was)].map(([id, w]) => [id, w.word]));
const one = (title: string, o?: Parameters<typeof row>[2]): string => words([row("x", title, o)]).x;

afterEach(() => __resetShortWords());

describe("the word of one terminal", () => {
  it.each([
    ["Fix login page", "Login"],
    ["Roadmap for January", "Roadmap"],
    ["review the orders", "Orders"],
    ["Deploy", "Deploy"],
    ["Release v2", "Release"],
    ["don't panic", "Don't"],
    ["«Überblick» … schreiben", "Überblick"],
    ["\u{1F527} KB-12: wire the rail", "Wire"],
    ["KB-12: wire the rail", "Wire"],
    // Nothing but what is asked for, or nothing but small words: better than no word.
    ["Fix", "Fix"],
    ["the", "The"],
    // The project is said by its picture already.
    ["shop basket", "Basket"],
    ["Basket of the shop", "Basket"],
  ])("%s is %s", (title, want) => {
    expect(one(title)).toBe(want);
  });

  it("a word that fits comes before a longer one that would be cut", () => {
    expect(one("Internationalisation docs")).toBe("Docs");
    expect(one("Internationalisation")).toMatch(/^Internat/);
  });

  it("with no name of its own a terminal takes its program's", () => {
    expect(one(STARTING_TITLE, { titleSource: "memory" })).toBe("Claude");
    expect(one("shop, omp, 14:32", { titleSource: "fallback", harness: "omp" })).toBe("Omp");
    expect(one("…", { harness: "" })).toBe("Terminal");
  });

  it("is never wider than there is room for", () => {
    for (const t of ["MMMMMMMMMMM", "WWWWWWWW", "Illumination", "日本語のターミナル", "administrator", "aaaaaaaaaaaaaaaa"]) {
      expect(wordEm(one(t)), t).toBeLessThanOrEqual(WORD_EM);
      expect(one(t).length).toBeGreaterThan(2);
    }
  });
});

describe("several terminals", () => {
  it("two with one name differ: by another word when there is one, else by a number, the oldest first", () => {
    expect(words([row("b", "Fix login page", { started: 2 }), row("a", "Fix login form", { started: 1 })])).toEqual({ a: "Login", b: "Page" });
    expect(words([3, 1, 2].map((n) => row(`t${n}`, "Fix login", { started: n })))).toEqual({ t1: "Login", t2: "Login 2", t3: "Login 3" });
  });

  it("no two of a hundred are the same, and each still fits", () => {
    const all = Object.values(words(Array.from({ length: 100 }, (_, i) => row(`t${i}`, "Fix administration", { started: i }))));
    expect(new Set(all).size).toBe(100);
    for (const w of all) expect(wordEm(w), w).toBeLessThanOrEqual(WORD_EM);
  });

  it("a terminal keeps its word when another one comes or goes, and takes a new one with a new name", () => {
    const [a, b] = [row("a", "Fix login", { started: 1 }), row("b", "Fix login", { started: 2 })];
    const both = pickWords([a, b], NONE);
    expect(words([b], both)).toEqual({ b: "Login 2" });
    expect(words([row("c", "Fix login", { started: 0 }), b, a], both)).toEqual({ a: "Login", b: "Login 2", c: "Login 3" });
    expect(words([a, row("b", "Write docs", { started: 2 })], both)).toEqual({ a: "Login", b: "Docs" });
  });

  it("the page keeps them while the list is empty for a moment", () => {
    const [a, b] = [row("a", "Fix login", { started: 1 }), row("b", "Fix login", { started: 2 })];
    shortWords([a, b]);
    expect(shortWords([]).size).toBe(0);
    expect(shortWords([b]).get("b")?.word).toBe("Login 2");
  });
});
