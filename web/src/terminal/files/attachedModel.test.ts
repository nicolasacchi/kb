// FILESTAB - what was sent, and what a name says of a file.
import { describe, expect, it } from "vitest";
import type { FsEntry } from "../../api/generated/FsEntry";
import { attachedFiles, shaOf, shortName, wasSent } from "./attachedModel";
import { endingOf, openKind, refKind } from "./fileKinds";

const A = "a".repeat(64);
const entry = (name: string, mtime_unix = 1): FsEntry => ({ name, kind: "file", bytes: 1, mtime_unix, hidden: false });

describe("attached files", () => {
  it("only the runner's own prefix is taken off a name", () => {
    expect(shortName("0123456789ab-a-b.txt")).toBe("a-b.txt");
    expect(shortName("2026-report.txt")).toBe("2026-report.txt");
    expect(shortName("0123456789AB-a.txt")).toBe("0123456789AB-a.txt");
    expect(shortName("0123456789ab-")).toBe("0123456789ab-");
  });

  it("a file was sent here when it has a name the runner gives", () => {
    for (const name of ["0123456789ab-a-b.txt", `${A}.png`]) expect(wasSent(name)).toBe(true);
    for (const name of ["a.txt", "0123456789AB-a.txt", "0123456789ab-", `${A}png`, `${A.slice(1)}.png`, "0123456789ab-a b"]) expect(wasSent(name)).toBe(false);
  });

  it("the newest first, by name within one second; an absent listing is none", () => {
    expect(attachedFiles([entry("b", 1), entry("c", 2), entry("a", 1)]).map((e) => e.name)).toEqual(["c", "a", "b"]);
    expect(attachedFiles(undefined)).toEqual([]);
  });

  it("the start of the contents' hash is read off the name, however the runner gave it", () => {
    expect([shaOf("0123456789ab-x.txt"), shaOf(`${A}.png`), shaOf("a.txt")]).toEqual(["0123456789ab", "a".repeat(12), null]);
  });
});

describe("fileKinds", () => {
  it.each([
    ["a.PNG", "picture", "image"],
    ["a.avif", "picture", "other"],
    ["dir.d/a.md", "document", "text"],
    ["a.svg", "document", "text"],
    ["a.html", "page", "text"],
    ["a.rs", "text", "text"],
    ["Makefile", "text", "other"],
    ["a.pdf", "text", "pdf"],
    ["a.zip", "text", "other"],
  ])("%s: %s, %s", (name, open, ref) => {
    expect([openKind(name), refKind(name)]).toEqual([open, ref]);
  });

  it("a dot in a folder, or at the start of a name, is no ending", () => {
    expect([endingOf("v1.2/LICENSE"), endingOf(".gitignore"), endingOf("a.tar.GZ")]).toEqual(["", "", "gz"]);
  });
});
