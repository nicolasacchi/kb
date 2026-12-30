import { describe, expect, it } from "vitest";
import type { CorpusKind } from "../api/generated/CorpusKind";
import { corpusGroups, corpusJumps, matchCorpora, type MenuCorpus } from "./corpusGroups";

const DAY = 24 * 60 * 60;
const NOW = 1_000 * DAY;
/** A corpus whose newest document arrived `days` ago. */
const doc = (name: string, days: number | null, over: Partial<MenuCorpus> = {}): MenuCorpus => ({
  name,
  kind: "documents",
  memory_scope: null,
  doc_count: 5,
  newest_doc_at: days === null ? null : NOW - days * DAY,
  ...over,
});
const other = (name: string, kind: CorpusKind, over: Partial<MenuCorpus> = {}) => doc(name, 0, { kind, ...over });
const names = (rows: readonly MenuCorpus[]) => rows.map((r) => r.name);

/** Ten corpora of documents, then the other kinds. */
const MANY: MenuCorpus[] = [
  doc("archive", 61),
  doc("blank", null, { doc_count: 0 }),
  doc("cooking", 3),
  doc("drafts", 1),
  doc("essays", 60),
  doc("frozen", 1, { paused: true }),
  doc("garden", 3),
  doc("house", null),
  doc("ideas", 10),
  doc("journal", 20),
  other("memory-alpha", "memory", { memory_scope: "project" }),
  other("sessions", "sessions", { memory_scope: "global" }),
  other("uploads", "files"),
];

describe("corpusGroups", () => {
  it("lists the last used, then the ones that still receive documents, then one closed group", () => {
    const g = corpusGroups(MANY, ["journal", "archive"], NOW);
    expect(g.small).toBe(false);
    expect(names(g.recent)).toEqual(["journal", "archive"]);
    // Newest arrival first; the same day by name; 60 days is still active.
    expect(names(g.active)).toEqual(["drafts", "cooking", "garden", "ideas", "essays"]);
    // Empty, paused, without a date; the files corpus closes the list.
    expect(names(g.more)).toEqual(["blank", "frozen", "house", "uploads"]);
    expect(names(g.elsewhere)).toEqual(["memory-alpha", "sessions"]);
    expect(g.here).toEqual([]);
  });

  it("puts each corpus in one group only", () => {
    const g = corpusGroups(MANY, ["drafts", "journal"], NOW, ["cooking", "drafts"]);
    expect(names(g.here)).toEqual(["cooking", "drafts"]);
    expect(names(g.recent)).toEqual(["journal"]);
    const all = names([...g.here, ...g.recent, ...g.active, ...g.more, ...g.elsewhere]);
    expect([...all].sort()).toEqual(names(MANY).sort());
  });

  it("recent holds at most five, and never a name that is gone or holds no documents", () => {
    const used = ["gone", "memory-alpha", "uploads", "archive", "blank", "cooking", "drafts", "essays", "frozen"];
    expect(names(corpusGroups(MANY, used, NOW).recent)).toEqual(["archive", "blank", "cooking", "drafts", "essays"]);
  });

  it("with eight or fewer nothing is closed: all by name, files last", () => {
    const few = [...MANY.filter((k) => !["archive", "house", "journal"].includes(k.name)), other("memory", "memory")];
    const g = corpusGroups(few, ["ideas"], NOW);
    expect(g.small).toBe(true);
    expect(names(g.recent)).toEqual(["ideas"]);
    expect(names(g.active)).toEqual(["blank", "cooking", "drafts", "essays", "frozen", "garden", "uploads"]);
    expect(g.more).toEqual([]);
    // One more listed corpus closes the quiet ones again. Memories do not count.
    expect(corpusGroups([...few, doc("archive", 61)], [], NOW).small).toBe(false);
    expect(corpusGroups([...few, other("memory-beta", "memory")], [], NOW).small).toBe(true);
  });

  it("an install without a corpus of documents lists what it has, each once", () => {
    const g = corpusGroups(MANY.filter((k) => k.kind !== "documents"), ["sessions"], NOW);
    expect(names(g.recent)).toEqual(["sessions"]);
    expect(names(g.active)).toEqual(["memory-alpha", "uploads"]);
    expect(g.elsewhere).toEqual([]);
  });

  it("a daemon that does not date its documents still lists every corpus", () => {
    const old = MANY.map((k) => ({ ...k, newest_doc_at: undefined }));
    const g = corpusGroups(old, ["drafts"], NOW);
    expect(g.active).toEqual([]);
    expect(g.more).toHaveLength(10);
  });
});

describe("matchCorpora", () => {
  it("finds the text anywhere, the names that start with it first", () => {
    const rows = [doc("my-notes", 1), doc("Notes", 1), doc("papers", 1), doc("notes-old", 1)];
    expect(names(matchCorpora(rows, " NOTES "))).toEqual(["Notes", "notes-old", "my-notes"]);
    expect(matchCorpora(rows, "zzz")).toEqual([]);
  });
});

describe("corpusJumps (Ctrl+K)", () => {
  it("offers at most three names that start with two letters or more", () => {
    const rows = ["notes-a", "notes-b", "notes-c", "notes-d", "my-notes"].map((n) => doc(n, 1));
    expect(names(corpusJumps(rows, "No"))).toEqual(["notes-a", "notes-b", "notes-c"]);
    expect(corpusJumps(rows, "n")).toEqual([]);
    expect(corpusJumps(rows, "otes")).toEqual([]);
    expect(corpusJumps(undefined, "notes")).toEqual([]);
  });

  it("offers no memory, session or files corpus", () => {
    for (const text of ["memory", "sessions", "uploads"]) expect(corpusJumps(MANY, text)).toEqual([]);
  });
});
