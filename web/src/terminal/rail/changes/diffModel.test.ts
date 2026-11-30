import { describe, expect, it } from "vitest";
import { classifyDiff, diffStats, errorWords, formatBytes, stateWords, statsText } from "./diffModel";

const SAMPLE = [
  "diff --git a/a.txt b/a.txt",
  "index 1..2 100644",
  "--- a/a.txt",
  "+++ b/a.txt",
  "@@ -1,3 +1,3 @@ fn",
  " keep",
  "-gone",
  "+added",
  "--- looks like a header",
  "+++ looks like one too",
  "\\ No newline at end of file",
  "diff --git a/b.txt b/b.txt",
  "--- a/b.txt",
  "+++ b/b.txt",
  "@@ -1 +1 @@",
  "-x",
  "+y",
  "",
].join("\n");

describe("classifyDiff", () => {
  it("classes headers as meta only before a hunk and +/- inside one", () => {
    const kinds = classifyDiff(SAMPLE).map((l) => l.kind);
    expect(kinds).toEqual([
      "meta", "meta", "meta", "meta", "hunk", "ctx", "del", "add", "del", "add", "meta",
      "meta", "meta", "meta", "hunk", "del", "add",
    ]);
  });

  it("drops only the final empty element and keeps the text verbatim", () => {
    const lines = classifyDiff("@@ -1 +1 @@\n-a\n+b\n");
    expect(lines.map((l) => l.text)).toEqual(["@@ -1 +1 @@", "-a", "+b"]);
    expect(classifyDiff("")).toEqual([]);
  });

  it("derives +N -M from the text", () => {
    const s = diffStats(classifyDiff(SAMPLE));
    expect(s).toEqual({ added: 3, removed: 3 });
    expect(statsText(s)).toBe("+3 -3");
    expect(statsText(diffStats([]))).toBe("+0 -0");
  });
});

describe("state wording", () => {
  it("has a title and a reason for every non-diff state", () => {
    for (const st of [
      "clean",
      "untracked",
      "binary",
      "too-large",
      "not-a-repo",
      "no-git",
      "path-not-found",
      "runner-too-old",
    ] as const) {
      const w = stateWords(st, 300_000);
      expect(w.title.length, st).toBeGreaterThan(3);
      expect(w.reason.length, st).toBeGreaterThan(10);
    }
    expect(stateWords("too-large", 300_000).reason).toContain("293 KiB");
    expect(stateWords("runner-too-old", 0).reason).toContain("Update the host runner");
  });

  it("maps refusals and outages by status", () => {
    expect(errorWords(403, "x").kind).toBe("refused");
    expect(errorWords(422, "x").title).toBe("Not a regular file");
    expect(errorWords(503, "x").title).toBe("Terminal runner unavailable");
    expect(errorWords(500, "boom").reason).toBe("boom");
    expect(formatBytes(12)).toBe("12 B");
    expect(formatBytes(5 * 1024 * 1024)).toBe("5.0 MiB");
  });
});
