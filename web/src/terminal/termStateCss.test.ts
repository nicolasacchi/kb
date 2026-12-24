// TERMUI - the title bar's layout rules that behaviour relies on, pinned as source (jsdom has no
// layout; the real boxes are measured in a browser).

import { describe, expect, it } from "vitest";

const fs = (globalThis as unknown as { process: { getBuiltinModule(name: string): { readFileSync(path: string, enc: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const css = fs.readFileSync(decodeURIComponent(new URL("./termState.css", import.meta.url).pathname), "utf8");

/** The declarations of the first rule whose selector list ends in `sel`. */
function rule(sel: string): string {
  const i = css.indexOf(`${sel} {`);
  if (i < 0) throw new Error(`no rule for ${sel}`);
  return css.slice(css.indexOf("{", i) + 1, css.indexOf("}", i));
}

describe("termState.css: the bar's box never depends on what it shows", () => {
  it("the bar's block size is exactly one control, not a minimum: nothing in it can make the terminal below move", () => {
    const bar = rule(".kb-term .kb-term__bar");
    expect(bar).toMatch(/(^|\s)height:\s*var\(--ctl-h\);/);
    expect(bar).not.toContain("min-height");
    expect(bar).not.toContain("max-height");
  });

  it("the Find box's match note is one line", () => {
    expect(rule(".kb-term__bar .kb-term__findnote")).toMatch(/white-space:\s*nowrap;/);
  });

  it("the note's words are clipped, never removed, while the note is short", () => {
    const short = rule('.kb-term__bar[data-note="short"] .kb-term__findnote-rest');
    expect(short).toMatch(/position:\s*absolute;/);
    expect(short).toMatch(/overflow:\s*hidden;/);
    expect(short).not.toMatch(/display:\s*none/);
    expect(short).not.toMatch(/visibility:\s*hidden/);
  });

  it("an inline Find keeps room to type in and whole buttons: the box has its content's floor, the input's field 8em", () => {
    expect(rule(".kb-term__bar .kb-term__find")).toMatch(/min-width:\s*auto;/);
    expect(rule(".kb-term__bar .kb-term__find > *")).toMatch(/flex:\s*none;/);
    expect(rule(".kb-term__bar .kb-term__find > .kb-term__findfield")).toMatch(/min-width:\s*8em;/);
  });
});

describe("termState.css: pieces that are out of the bar", () => {
  it("everything but the Find box is out of sight and cannot take the focus while Find has the bar", () => {
    const i = css.indexOf('.kb-term__bar[data-find="over"] > :not(.kb-term__find),');
    expect(i).toBeGreaterThan(-1);
    const block = css.slice(i, css.indexOf("}", i));
    expect(block).toContain('.kb-term__bar[data-find="over"] > .kb-term__heading > *');
    // `visibility: hidden` takes a control out of the tab order; the box stays for the header to measure.
    expect(block).toMatch(/visibility:\s*hidden;/);
    expect(block).toMatch(/position:\s*absolute;/);
    expect(block).not.toMatch(/display:\s*none/);
  });

  it("a chip past the count that fits, a project and a program title with no room keep their box out of the flow", () => {
    const i = css.indexOf('.kb-term__bar[data-drop~="project"] .kb-term__project,');
    const block = css.slice(i, css.indexOf("}", i));
    for (const n of [0, 1, 2, 3, 4, 5, 6, 7]) expect(block, `count ${n}`).toContain(`.kb-term__bar[data-chips="${n}"] .kb-term__chips > `);
    expect(block).toContain('.kb-term__bar[data-drop~="title"] .kb-term__progtitle');
    expect(css).toContain('.kb-term__bar[data-drop~="caption"] .kb-term__caption-text,');
    expect(block).toMatch(/position:\s*absolute;/);
    expect(block).toMatch(/visibility:\s*hidden;/);
  });
});

describe("termState.css: marks that must show in every theme", () => {
  it("the rule between two groups of icons uses the stronger rule token", () => {
    const line = rule(".kb-term__tgroup + .kb-term__tgroup::before");
    expect(line).toContain("var(--rule-hi)");
  });

  it("the danger icon's hover is a tint of its own colour, not the kit's fill", () => {
    const hover = css.slice(css.lastIndexOf(".kb-term__bar .kb-term__vbtn--danger:hover:not(:disabled) {"));
    expect(hover.slice(0, hover.indexOf("}"))).toMatch(/background:\s*color-mix\(in srgb, var\(--err\) \d+%, transparent\);/);
  });
});
