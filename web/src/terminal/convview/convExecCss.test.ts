// EXEC - the Run here stylesheet, pinned as source (jsdom has no layout): it keeps the view sheets'
// rules (the view's palette only, no colour literal, no z-index number), the output scrolls inside
// itself, and the classes its buttons reuse are the ones that carry the phone touch size.

import { describe, expect, it } from "vitest";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
const read = (f: string): string => nodeFs.readFileSync(dir + f, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const css = read("convExec.css");

/** The declaration block of the FIRST rule of `sheet` whose selector list is exactly `sel`. */
function block(sheet: string, sel: string): string {
  const at = sheet.indexOf(`${sel} {`);
  expect(at, `rule ${sel}`).toBeGreaterThanOrEqual(0);
  return sheet.slice(at, sheet.indexOf("}", at));
}

describe("convExec.css", () => {
  it("reads only palette names convview.css declares", () => {
    const declared = new Set([...read("convview.css").matchAll(/(--kbcv-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
    const used = new Set([...css.matchAll(/var\((--kbcv-[a-z0-9-]+)/g)].map((m) => m[1]));
    expect(used.size).toBeGreaterThan(3);
    for (const name of used) expect(declared.has(name), name).toBe(true);
  });

  it("carries no hex or rgb colour literal and no z-index number", () => {
    expect(/#[0-9a-fA-F]{3,8}\b/.test(css)).toBe(false);
    expect(/rgba?\(/.test(css)).toBe(false);
    expect(/z-index:\s*\d/.test(css)).toBe(false);
  });

  it("the output keeps its line breaks and scrolls inside itself, both ways", () => {
    const out = block(css, ".kb-cvmd__execout");
    expect(out).toContain("white-space: pre");
    expect(out).toContain("overflow: auto");
    expect(out).toMatch(/max-height:\s*\d/);
  });

  it("an empty result takes no room: every box rule of it is scoped to a result that has a state", () => {
    for (const rule of css.split("}")) {
      const [sel, body] = rule.split("{");
      if (!body || !/\.kb-cvmd__execresult\b|\.kb-cvmd__exechead\b|\.kb-cvmd__execstatus\b/.test(sel)) continue;
      if (/padding|border|margin|min-height/.test(body)) expect(sel.trim(), sel).toContain(':not([data-state="none"])');
    }
  });

  it("the buttons reuse the classes that are a touch target on the phone", () => {
    const run = block(read("convMarkdown.css"), ".kb-convview[data-phone] .kb-cvmd__run");
    expect(run).toContain("min-width: var(--touch-min)");
    expect(run).toContain("height: var(--touch-min)");
    const copy = block(read("convphone.css"), ".kb-convview[data-phone] .kb-cvmd__copy");
    expect(copy).toContain("width: var(--touch-min)");
    expect(copy).toContain("height: var(--touch-min)");
  });

  // The desktop sizes the box by its content, so the line an armed button adds would widen it and take
  // the button, at the right end of the head, away from under the pointer.
  it("on the desktop the line under the head does not widen the box, and wraps so the whole command is read", () => {
    const view = read("convview.css");
    expect(block(view, ".kb-convview:not([data-phone]) .kb-convview__body .kb-cvmd > :is(.kb-cvmd__codebox, .kb-cvmd__tablewrap)")).toContain("width: max-content");
    expect(block(view, ".kb-convview:not([data-phone]) .kb-convview__body .kb-cvmd__codebox > .kb-cvmd__runstatus")).toContain("contain: inline-size");
    const line = block(read("convMarkdown.css"), ".kb-cvmd__runstatus");
    expect(line).toContain("white-space: pre-wrap");
    expect(line).toContain("overflow-wrap: anywhere");
  });

  it("on the phone the code follows a status line with text closely, whichever of the two it is", () => {
    const pre = block(css, ".kb-convview[data-phone] .kb-cvmd__codebox[data-run] .kb-cvmd__runstatus:not(:empty) ~ .kb-cvmd__pre");
    expect(pre).toContain("padding-top: 0.6em");
    const second = block(css, ".kb-convview[data-phone] .kb-cvmd__codebox[data-run] .kb-cvmd__runstatus:not(:empty) ~ .kb-cvmd__runstatus:not(:empty)");
    expect(second).toContain("margin-top: 0");
  });
});
