// FILESTAB - what is attached, what the kept list then leaves out, and what a name says of a file.
import { describe, expect, it } from "vitest";
import type { FsEntry } from "../../api/generated/FsEntry";
import type { KeptFile } from "../../api/generated/KeptFile";
import { attachedFiles, shortName, withoutAttached } from "./attachedModel";
import { endingOf, openKind, refKind } from "./fileKinds";

const A = "a".repeat(64);
const B = "b".repeat(64);
const entry = (name: string, mtime_unix = 1): FsEntry => ({ name, kind: "file", bytes: 1, mtime_unix, hidden: false });
const kept = (id: string, term_id: string | null, sha256: string): KeptFile => ({ id, name: `${id}.txt`, size: 1, kept_at: 1, term_id, mime: null, sha256, stub_rel: `u/${id}.html`, indexed: false });
const ids = (files: KeptFile[]): string[] => files.map((f) => f.id);

describe("attached files", () => {
  it("only the runner's own prefix is taken off a name", () => {
    expect(shortName("0123456789ab-a-b.txt")).toBe("a-b.txt");
    expect(shortName("2026-report.txt")).toBe("2026-report.txt");
    expect(shortName("0123456789AB-a.txt")).toBe("0123456789AB-a.txt");
    expect(shortName("0123456789ab-")).toBe("0123456789ab-");
  });

  it("the newest first, by name within one second; an absent listing is none", () => {
    expect(attachedFiles([entry("b", 1), entry("c", 2), entry("a", 1)]).map((e) => e.name)).toEqual(["c", "a", "b"]);
    expect(attachedFiles(undefined)).toEqual([]);
  });

  it("the kept list leaves out this terminal's files that are attached, by their contents; no other", () => {
    const files = [kept("here", "t1", A), kept("folder", "t1", B), kept("same", "t2", A), kept("shared", null, A)];
    expect(ids(withoutAttached(files, "t1", [entry(`${"a".repeat(12)}-x.txt`)]))).toEqual(["folder", "same", "shared"]);
    expect(ids(withoutAttached(files, "t1", []))).toEqual(["here", "folder", "same", "shared"]);
    // The listing is on its way: a row that would go again is not drawn.
    expect(ids(withoutAttached(files, "t1", "wait"))).toEqual(["same", "shared"]);
  });
});

describe("fileKinds", () => {
  it.each([
    ["a.PNG", "picture", "image"],
    ["a.avif", "picture", "other"],
    ["dir.d/a.md", "document", "text"],
    ["a.svg", "document", "text"],
    ["a.html", "page", "text"],
    ["a.rs", "plain", "text"],
    ["Makefile", "plain", "other"],
    ["a.pdf", "save", "pdf"],
    ["a.zip", "save", "other"],
  ])("%s: %s, %s", (name, open, ref) => {
    expect([openKind(name), refKind(name)]).toEqual([open, ref]);
  });

  it("a dot in a folder, or at the start of a name, is no ending", () => {
    expect([endingOf("v1.2/LICENSE"), endingOf(".gitignore"), endingOf("a.tar.GZ")]).toEqual(["", "", "gz"]);
  });
});
