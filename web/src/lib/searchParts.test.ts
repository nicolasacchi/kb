import { describe, expect, it } from "vitest";
import type { SearchHit } from "../api/client";
import type { CorpusRow } from "./corpora";
import { aboutWords, byWords, documentsElsewhere, lookOf, looksOf, memoryHits, postKind, postState, tooLong, whenOf, whenRange } from "./searchParts";

const KBS: CorpusRow[] = [
  { name: "notes", kind: "documents" },
  { name: "taken", kind: "files" },
  { name: "mem", kind: "memory" },
  { name: "talks", kind: "sessions" },
];
const hit = (kb: string | undefined, more: object = {}) => ({ kb, id: "x", ...more }) as unknown as SearchHit;
const kbsOf = (hits: SearchHit[]) => hits.map((h) => h.kb);

describe("the kinds", () => {
  it("an address that names none, or nonsense, is All", () => {
    expect([null, "all", "x", "memories"].map(lookOf)).toEqual(["all", "all", "all", "memories"]);
  });
  it("only what this install holds is offered", () => {
    expect(looksOf(KBS, true)).toEqual(["all", "documents", "conversations", "memories", "boards"]);
    expect(looksOf(KBS.slice(0, 3), false)).toEqual(["all", "documents", "memories"]);
    expect(looksOf(KBS.slice(0, 2), true)).toEqual(["all", "documents", "boards"]);
    expect(looksOf(KBS.slice(0, 2), false)).toEqual(["documents"]);
    expect(looksOf([], null)).toEqual(["documents"]);
  });
  it("while nobody knows whether there is a board, the chip is there where others are", () => {
    expect(looksOf(KBS, null)).toContain("boards");
    expect(looksOf(KBS.slice(0, 2), null)).toEqual(["documents"]);
  });
});

describe("a wide answer", () => {
  // An older daemon does not know `holds` and `except` and answers with everything.
  const all = [hit("notes"), hit("mem"), hit("taken"), hit("talks"), hit("new-one")];
  it("its documents are those of the other corpora, and no memory or transcript", () => {
    expect(kbsOf(documentsElsewhere(all, KBS, "notes"))).toEqual(["taken", "new-one"]);
    expect(kbsOf(documentsElsewhere(all, KBS, undefined))).toEqual(["notes", "taken", "new-one"]);
  });
  it("its memories leave out a forgotten one", () => {
    expect(kbsOf(memoryHits([...all, hit("mem", { kb_status: "forgotten" })], KBS))).toEqual(["mem"]);
  });
});

describe("what is only near", () => {
  const hits = [hit("notes", { id: "a" }), hit("notes", { id: "b", by_meaning: true }), hit("notes", { id: "c" })];
  const ids = (h: SearchHit[]) => h.map((x) => x.id);
  it("is apart from what holds the words, and each keeps its order", () => {
    const { found, near } = byWords(hits, false);
    expect([ids(found), ids(near)]).toEqual([["a", "c"], ["b"]]);
  });
  it("is the answer when only the meaning was asked", () => {
    expect(ids(byWords(hits, true).found)).toEqual(["a", "b", "c"]);
  });
});

describe("a time", () => {
  // Local time, so the test holds in every zone.
  const at = (day: number, hour = 0) => new Date(2026, 5, day, hour).getTime();
  const NOW = at(15, 13);
  it("is whole days of this clock, today among them", () => {
    expect(whenRange("today", NOW)).toEqual({ since_unix: at(15) / 1000 });
    expect(whenRange("yesterday", NOW)).toEqual({ since_unix: at(14) / 1000, until_unix: at(15) / 1000 });
    expect(whenRange("week", NOW)).toEqual({ since_unix: at(9) / 1000 });
    expect(whenRange("month", NOW)).toEqual({ since_unix: at(15 - 29) / 1000 });
    expect(whenRange(null, NOW)).toEqual({});
  });
  it("nonsense in the address is any time", () => {
    expect([null, "x", "week"].map(whenOf)).toEqual([null, null, "week"]);
  });
});

describe("a post", () => {
  it("says in plain words what it is and what became of it", () => {
    expect(postKind("tried")).toBe("tried and failed");
    expect(postState({ state: "open", archived: false })).toBe("");
    expect(postState({ state: "open", archived: true })).toBe("archived");
    expect(postState({ state: "answered", archived: true })).toBe("answered");
  });
});

describe("a long text", () => {
  it("is measured in characters, as the daemon does", () => {
    expect(tooLong("\u{1F600}".repeat(500))).toBe(false);
    expect(tooLong("x".repeat(501))).toBe(true);
  });
});

describe("the words that find nothing", () => {
  const near = { text: "the raspberry text", changed: [{ asked: "rasberry", there: "raspberry" }] };
  const of = (question: string, over: object, nothing = true) =>
    aboutWords(question, { missing: [], near: null, each_found: false, ...over }, nothing);

  it("the one word is named, and the question with the word that is there is proposed", () => {
    const said = of("the rasberry text", { missing: ["rasberry"], near });
    expect(said).toEqual({ near: "the raspberry text", say: "“rasberry” is the word that finds nothing." });
    expect(of("a zzq and a qzz", { missing: ["zzq", "qzz"] }).say).toBe("“zzq” and “qzz” are the words that find nothing.");
  });
  it("a question of one word is not told what it was told already", () => {
    expect(of("zzyzx", { missing: ["zzyzx"] })).toEqual({ near: null, say: null });
  });
  it("when each word is there, that is said, and only where nothing was found", () => {
    expect(of("paint shed", { each_found: true }).say).toBe("Each word is there by itself, but not all of them together.");
    expect(of("paint shed", { each_found: true }, false)).toEqual({ near: null, say: null });
  });
  it("with a hit on the page a proposal needs a word that is nowhere", () => {
    expect(of("the rasberry text", { near }, false).near).toBeNull();
    expect(of("the rasberry text", { missing: ["rasberry"], near }, false).near).toBe("the raspberry text");
  });
  it("nothing is known, nothing is said", () => {
    expect(aboutWords("paint shed", undefined, true)).toEqual({ near: null, say: null });
    expect(of("paint shed", {})).toEqual({ near: null, say: null });
  });
});
