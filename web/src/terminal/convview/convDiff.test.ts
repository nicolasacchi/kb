import { describe, expect, it } from "vitest";
import { diffKind, diffLines, looksLikeDiff } from "./convDiff";

describe("diffKind", () => {
  it("classifies +, -, @@ and file headers", () => {
    expect(diffKind("+added")).toBe("add");
    expect(diffKind("-removed")).toBe("del");
    expect(diffKind("@@ -1,2 +1,3 @@")).toBe("hunk");
    expect(diffKind("--- a/x.ts")).toBe("meta");
    expect(diffKind("+++ b/x.ts")).toBe("meta");
    expect(diffKind(" context")).toBe("ctx");
    expect(diffKind("")).toBe("ctx");
  });
});

describe("looksLikeDiff", () => {
  it("accepts a hunk with changes, and a ---/+++ header with changes", () => {
    expect(looksLikeDiff("@@ -1 +1 @@\n-a\n+b")).toBe(true);
    expect(looksLikeDiff("--- a/f\n+++ b/f\n-a\n+b")).toBe(true);
  });

  it("leaves other text untouched: a dash list, a header without changes, plain output", () => {
    expect(looksLikeDiff("- one\n- two\n- three")).toBe(false);
    expect(looksLikeDiff("@@ -1 +1 @@\n context only")).toBe(false);
    expect(looksLikeDiff("total 4\ndrwxr-xr-x 2 u g 64 file\n")).toBe(false);
    expect(looksLikeDiff("")).toBe(false);
  });

  it("gives up on a very long text instead of scanning it", () => {
    const big = `@@ -1 +1 @@\n${"+x\n".repeat(6000)}`;
    expect(looksLikeDiff(big)).toBe(false);
  });
});

describe("diffLines", () => {
  it("keeps every line and joins back to the source", () => {
    const text = "@@ -1 +1 @@\n-a\n+b\n c";
    const lines = diffLines(text);
    expect(lines.map((l) => l.kind)).toEqual(["hunk", "del", "add", "ctx"]);
    expect(lines.map((l) => l.text).join("\n")).toBe(text);
  });
});
