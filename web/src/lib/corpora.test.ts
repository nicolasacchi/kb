import { describe, expect, it } from "vitest";
import {
  defaultKb,
  documentCorpora,
  groupByKind,
  isDocumentKb,
  kindOf,
  memoryHref,
  offeredKb,
  onlyDocumentCorpora,
  outsideDocuments,
  withKinds,
  type CorpusRow,
} from "./corpora";

const ALL: CorpusRow[] = [
  { name: "memory", kind: "memory", memory_scope: "global" },
  { name: "memory-alpha", kind: "memory", memory_scope: "project" },
  { name: "notes", kind: "documents", memory_scope: null },
  { name: "papers", kind: "documents", memory_scope: null },
  { name: "sessions", kind: "sessions", memory_scope: "global" },
  { name: "uploads", kind: "files", memory_scope: null },
];
const names = (rows: readonly CorpusRow[]) => rows.map((r) => r.name);

describe("kindOf", () => {
  it("is what the daemon says, else what the memory scope suggests", () => {
    expect(kindOf({ name: "sessions", kind: "sessions", memory_scope: "global" })).toBe("sessions");
    expect(kindOf({ name: "a", memory_scope: "global" })).toBe("memory");
    expect(kindOf({ name: "a", memory_scope: null })).toBe("documents");
    expect(kindOf({ name: "memory-notes" })).toBe("documents");
  });
});

describe("documentCorpora and the default corpus", () => {
  it("keeps the rows that hold documents, in the server's order", () => {
    expect(names(documentCorpora(ALL))).toEqual(["notes", "papers"]);
    expect(defaultKb(ALL)).toBe("notes");
  });

  it("is every row when none holds documents", () => {
    const only = ALL.filter((k) => k.kind === "memory" || k.kind === "sessions");
    expect(names(documentCorpora(only))).toEqual(["memory", "memory-alpha", "sessions"]);
    expect(defaultKb(only)).toBe("memory");
    const mixed: CorpusRow[] = [{ name: "all", kind: "memory", memory_scope: "global" }];
    expect(names(documentCorpora(mixed))).toEqual(["all"]);
    expect(isDocumentKb("all", mixed)).toBe(true);
  });

  it("has no default before the list has loaded, nor on an empty daemon", () => {
    expect(defaultKb(undefined)).toBeNull();
    expect(defaultKb([])).toBeNull();
  });
});

describe("isDocumentKb", () => {
  it("knows documents from the rest, and never rejects what it cannot judge", () => {
    expect(isDocumentKb("notes", ALL)).toBe(true);
    for (const n of ["memory", "memory-alpha", "sessions", "uploads"]) expect(isDocumentKb(n, ALL)).toBe(false);
    expect(isDocumentKb("memory", undefined)).toBe(true);
    expect(isDocumentKb("gone", ALL)).toBe(true);
  });
});

describe("the lists that ask where to save", () => {
  it("start on the wanted corpus when they offer it, else on their first", () => {
    const docs = documentCorpora(ALL);
    expect(offeredKb(docs, "papers")).toBe("papers");
    expect(offeredKb(docs, "memory-alpha")).toBe("notes");
    expect(offeredKb(docs, null)).toBe("notes");
    expect(offeredKb([], "papers")).toBe("");
  });

  it("stay empty where only documents will do", () => {
    expect(names(onlyDocumentCorpora(ALL))).toEqual(["notes", "papers"]);
    expect(onlyDocumentCorpora([{ name: "all", kind: "memory", memory_scope: "global" }])).toEqual([]);
  });
});

describe("groupByKind", () => {
  it("shows every row once, under Documents, Files, Memories, Sessions", () => {
    expect(groupByKind(ALL).map((g) => [g.title, names(g.rows)])).toEqual([
      ["Documents", ["notes", "papers"]],
      ["Files", ["uploads"]],
      ["Memories", ["memory", "memory-alpha"]],
      ["Sessions", ["sessions"]],
    ]);
  });

  it("leaves out an empty group", () => {
    expect(groupByKind([{ name: "notes" }]).map((g) => g.kind)).toEqual(["documents"]);
    expect(groupByKind([])).toEqual([]);
  });
});

describe("withKinds", () => {
  it("tells by name what each row holds; a name nobody knows counts as documents", () => {
    const rows = withKinds([{ name: "sessions" }, { name: "new" }], ALL);
    expect(rows).toEqual([{ name: "sessions", kind: "sessions" }, { name: "new", kind: undefined }]);
    expect(groupByKind(rows).map((g) => g.title)).toEqual(["Documents", "Sessions"]);
    expect(withKinds([{ name: "sessions" }], undefined)).toEqual([{ name: "sessions", kind: undefined }]);
  });
});

describe("outsideDocuments", () => {
  it("is Memory and everything under Worklog, by path segment", () => {
    for (const p of ["/memory", "/sessions", "/sessions/s1", "/slates", "/slates/kb", "/replay/a/b", "/day"]) {
      expect(outsideDocuments(p), p).toBe(true);
    }
    for (const p of ["/", "/a/memory-alpha/x.html", "/search", "/lists", "/notes", "/sessionsfoo", "/settings"]) {
      expect(outsideDocuments(p), p).toBe(false);
    }
  });
});

describe("memoryHref", () => {
  it("opens one project's memories, or the global ones", () => {
    expect(memoryHref({ name: "memory-alpha", memory_scope: "project" })).toBe(
      "/memory?scope=project&project=memory-alpha",
    );
    expect(memoryHref({ name: "memory", memory_scope: "global" })).toBe("/memory?scope=global");
  });
});
