// GLANCE5: source pins for the phone Now band (no nested scroller, 44 px group toggles, the needs-you count).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const css = fs
  .readFileSync(decodeURIComponent(new URL("./sessions.css", import.meta.url).pathname), "utf8")
  .replace(/\/\*[\s\S]*?\*\//g, "");

const rule = (sel: string): string => {
  const esc = sel.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const m = css.match(new RegExp(`:root:root ${esc} \\{([^}]*)\\}`));
  expect(m, `rule ${sel}`).not.toBeNull();
  return (m as RegExpMatchArray)[1];
};

describe("phone Now band (GLANCE5)", () => {
  it("the band is not a scroller: no max-height, no overflow, no 45vh anywhere", () => {
    const band = rule(".kb-nowf");
    expect(band).not.toMatch(/max-height/);
    expect(band).not.toMatch(/overflow/);
    expect(css).not.toContain("45vh");
    expect(band).toMatch(/flex: 0 1 auto/);
  });

  it("the summary does not stick to anything", () => {
    expect(rule(".kb-nowf__top")).toMatch(/position: static/);
  });

  it("the group toggle is a 44 px target and the needs-you count is styled with real tokens", () => {
    expect(rule(".kb-nowf__group-toggle")).toMatch(/min-height: var\(--touch-min\)/);
    const need = rule(".kb-nowf__group-needyou");
    expect(need).toMatch(/color: var\(--danger\)/);
    expect(need).toMatch(/font-size: var\(--fs-xs\)/);
  });

  it("the take line is a 44 px link above the card's stretched session link", () => {
    expect(rule(".kb-nowf__link--session::after")).toMatch(/inset: 0/);
    const take = rule(".kb-take-line");
    expect(take).toMatch(/position: relative/);
    expect(take).toMatch(/z-index: var\(--z-bar\)/);
    expect(rule(".kb-nowf__row")).toMatch(/isolation: isolate/);
    expect(take).toMatch(/min-height: var\(--touch-min\)/);
  });
});
