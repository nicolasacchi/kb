// What is a reference and what is only words: the forms of the shared file, which the daemon is held to as well
// (`crates/kb-core/src/found_ref.rs`).
import { describe, expect, it } from "vitest";
import { searchAsks } from "../test/searchAsks";
import { pastedKind } from "./foundRef";

describe("a pasted text", () => {
  it.each(searchAsks.pasted.map((p) => [p.text, p.kind] as const))("%j is %s", (text, kind) => {
    expect(pastedKind(text)).toBe(kind);
  });

  it("a path that climbs, a wrong name and a strange scheme are no reference", () => {
    for (const text of ["/a/notes/../other/x.html", "/a/notes/..%2F..%2Fx.html", "session://", "/a/notes/", "/a/No%20Name/x.html", "ftp://kb.example.com/a/notes/x.html", "notes#+7", "notes#0", "x".repeat(2049)]) {
      expect(pastedKind(text), text.slice(0, 40)).toBeNull();
    }
  });
});
