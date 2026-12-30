import { describe, expect, it } from "vitest";
import type { SearchHit } from "../api/client";
import type { CorpusRow } from "./corpora";
import { searchSections } from "./searchSections";

const hit = (kb: string | undefined, id: string) => ({ kb, id, title: id, source_relative: `${id}.html` }) as unknown as SearchHit;
const KBS: CorpusRow[] = [
  { name: "memory-alpha", kind: "memory", memory_scope: "project" },
  { name: "memory-beta", kind: "memory", memory_scope: "project" },
  { name: "notes", kind: "documents" },
  { name: "papers", kind: "documents" },
  { name: "sessions", kind: "sessions" },
  { name: "uploads", kind: "files" },
];
const shape = (hits: SearchHit[], transcripts = false) =>
  searchSections(hits, KBS, transcripts).map((s) => [s.title, s.hits.map((h) => `${h.kb}:${h.id}`)]);

describe("searchSections", () => {
  it("puts the documents first, by corpus, and all memories in one section in the server's order", () => {
    expect(
      shape([
        hit("memory-beta", "m1"),
        hit("papers", "p1"),
        hit("memory-alpha", "m2"),
        hit("memory-beta", "m3"),
        hit("notes", "n1"),
        hit("notes", "n2"),
      ]),
    ).toEqual([
      ["notes", ["notes:n1", "notes:n2"]],
      ["papers", ["papers:p1"]],
      ["Memories", ["memory-beta:m1", "memory-alpha:m2", "memory-beta:m3"]],
    ]);
  });

  it("files and a corpus nobody knows are ordinary corpus sections", () => {
    expect(shape([hit("uploads", "u"), hit("gone", "g"), hit(undefined, "x")]).map(([t]) => t)).toEqual([
      "uploads",
      "gone",
      "(unknown)",
    ]);
  });

  it("asked-for transcripts are one Sessions section, wherever they are kept", () => {
    expect(shape([hit("sessions", "s1"), hit("memory-alpha", "s2")], true)).toEqual([
      ["Sessions", ["sessions:s1", "memory-alpha:s2"]],
    ]);
  });

  it("keeps two hits with one id in two corpora apart", () => {
    const s = searchSections([hit("notes", "same"), hit("memory-alpha", "same")], KBS);
    expect(s.map((x) => x.key)).toEqual(["kb:notes", "kind:memory"]);
    expect(s.map((x) => x.hits[0].kb)).toEqual(["notes", "memory-alpha"]);
  });
});
