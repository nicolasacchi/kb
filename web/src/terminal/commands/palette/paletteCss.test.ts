// DK-TERM-B: the palette drew its borders with `border: var(--pad-1) solid ...`, a SPACING token used as a
// width (4px at density 1, so every field, button and badge carried a heavy frame). A border is 1px.
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./palette.css", import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

describe("palette.css borders", () => {
  it("never takes a border width from a spacing token", () => {
    expect(css).not.toMatch(/border(-(top|right|bottom|left))?(-width)?:\s*var\(--pad-/);
  });

  it("keeps a 1px solid frame on the dialog, fields, buttons and the badge", () => {
    expect(css.match(/border:\s*1px solid var\(--rule(-hi)?\)/g)?.length).toBe(4);
  });
});
