// `--ink-faint` is for lines and marks: no text of kb-code is painted with it. (kb's own sheets and the shared
// ones have the same rule in ui/src/themes/ink.contrast.test.ts.)
import { describe, expect, it } from "vitest";

const fs = (globalThis as any).process.getBuiltinModule("node:fs") as typeof import("node:fs");

describe("the decorative ink", () => {
  it("paints no text", () => {
    const src = new URL("../", import.meta.url);
    const sheets = fs.readdirSync(src, { recursive: true }).map(String).filter((f) => f.endsWith(".css"));
    expect(sheets.length).toBeGreaterThan(10);
    for (const f of sheets) {
      expect(fs.readFileSync(new URL(f, src), "utf8"), f).not.toMatch(/(?:^|[\s;{])color:\s*var\(--ink-faint/);
    }
  });
});
