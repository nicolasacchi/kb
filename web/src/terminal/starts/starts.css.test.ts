// The launcher's first view on a phone, pinned as source (jsdom has no layout).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./starts.css", import.meta.url).pathname), "utf8");
const phone = css.slice(css.indexOf("@media (pointer: coarse), (max-width: 860px)"));

describe("the projects on a phone", () => {
  it("each button of a row, and the two at the foot, is a full touch target of its own", () => {
    const rule = /((?:\s*\.[\w-]+,)*\s*\.[\w-]+)\s*\{\s*min-height:\s*var\(--touch-min\);/.exec(phone)?.[1] ?? "";
    for (const c of [".kb-start__next", ".kb-start__change", ".kb-starts__all", ".kb-starts__door"]) expect(rule).toContain(c);
    // They do not touch: a tap between two hits neither.
    expect(/\.kb-start\s*\{([^}]*)\}/.exec(phone)?.[1]).toMatch(/gap:\s*var\(--pad-2\)/);
  });

  it("the row's large part has the whole width; its last session and Change share the next line", () => {
    expect(phone).toMatch(/grid-template-areas:\s*"go go"\s*"next change"/);
  });

  it("a long name is cut in its own line and never widens the sheet", () => {
    const text = /\.kb-start__nexttext\s*\{([^}]*)\}/.exec(css)?.[1] ?? "";
    for (const d of [/min-width:\s*0/, /overflow:\s*hidden/, /text-overflow:\s*ellipsis/]) expect(text).toMatch(d);
    expect(css).toMatch(/grid-template-columns:\s*minmax\(0, 1fr\) auto/);
  });
});
