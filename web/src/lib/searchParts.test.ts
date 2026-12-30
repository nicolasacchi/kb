import { describe, expect, it } from "vitest";
import type { SearchHit } from "../api/client";
import type { RecollectSessionOut } from "../api/generated/RecollectSessionOut";
import type { CorpusRow } from "./corpora";
import { aroundWords, conversationLine, documentsElsewhere, lookOf, looksOf, memoryHits } from "./searchParts";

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
    expect(looksOf(KBS)).toEqual(["all", "documents", "conversations", "memories"]);
    expect(looksOf(KBS.slice(0, 3))).toEqual(["all", "documents", "memories"]);
    expect(looksOf(KBS.slice(0, 2))).toEqual(["documents"]);
    expect(looksOf([])).toEqual(["documents"]);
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

describe("the line of a conversation", () => {
  const s = (more: object) => ({ display_name: "The name", ...more }) as unknown as RecollectSessionOut;
  it("is the text that holds the words, wherever that is", () => {
    const both = { summary: "about disks", first_user_prompt: "why is it slow", outcome: "The index was moved." };
    expect(conversationLine(s(both), "index")).toBe("The index was moved.");
    expect(conversationLine(s(both), "SLOW")).toBe("why is it slow");
  });
  it("found by its meaning alone, it is what was asked", () => {
    expect(conversationLine(s({ summary: "about disks", first_user_prompt: "why is it slow" }), "latency")).toBe("why is it slow");
  });
  it("does not say the name twice", () => {
    expect(conversationLine(s({ first_user_prompt: "The name" }), "name")).toBe("");
  });
});

describe("aroundWords", () => {
  it("brings the first match into a short piece of the text, on a word", () => {
    const text = `${"before ".repeat(40)}the needle ${"after ".repeat(80)}`;
    const cut = aroundWords(text, ["needle"]);
    expect(cut.indexOf("needle")).toBeGreaterThan(0);
    expect(cut.indexOf("needle")).toBeLessThan(70);
    expect(cut.startsWith("… before")).toBe(true);
    expect(cut.endsWith(" …")).toBe(true);
  });
  it("leaves a short text as it is", () => {
    expect(aroundWords("a short text", ["text"])).toBe("a short text");
  });
});
