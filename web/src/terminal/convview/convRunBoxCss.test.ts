// RUNS - the sheet of the small terminals, pinned as source (jsdom has no layout): the view's palette
// only, nothing widens the block, and on the phone everything that is pressed is a touch target.

import { describe, expect, it } from "vitest";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
const read = (f: string): string => nodeFs.readFileSync(dir + f, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const css = read("convRunBox.css");

function block(sel: string): string {
  const at = css.indexOf(`\n${sel} {`);
  expect(at, `rule ${sel}`).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf("}", at));
}

describe("convRunBox.css", () => {
  it("reads only palette names convview.css declares, and carries no colour literal", () => {
    const declared = new Set([...read("convview.css").matchAll(/(--kbcv-[a-z0-9-]+)\s*:/g)].map((m) => m[1]));
    const used = new Set([...css.matchAll(/var\((--kbcv-[a-z0-9-]+)/g)].map((m) => m[1]));
    expect(used.size).toBeGreaterThan(3);
    for (const name of used) expect(declared.has(name), name).toBe(true);
    expect(/#[0-9a-fA-F]{3,8}\b|rgba?\(|z-index:\s*\d/.test(css)).toBe(false);
  });

  it("the commands wrap and nothing widens the block", () => {
    expect(block(".kb-run__list")).toContain("contain: inline-size");
    expect(block(".kb-run__part")).toContain("contain: inline-size");
    expect(block(".kb-run__cmd")).toContain("white-space: pre-wrap");
  });

  it("the height RunBox.tsx names is the terminal's: 19em less half an em at each side", () => {
    expect(block(".kb-run__screen")).toMatch(/height: 19em;[\s\S]*padding: 0\.5em;/);
  });

  it("touch targets on the phone", () => {
    for (const sel of [".kb-convview[data-phone] .kb-run__btn", ".kb-convview[data-phone] .kb-run__pick"]) expect(block(sel)).toContain("min-height: var(--touch-min)");
    expect(block(".kb-run__type > input")).toContain("font-size: var(--fs-input)");
  });
});
