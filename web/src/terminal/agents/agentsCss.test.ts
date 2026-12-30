// AGENTSUI - the stylesheet contract, pinned as source (jsdom has no layout; the real boxes are measured by the two
// e2e specs).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./agents.css", import.meta.url).pathname), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

function block(sel: string): string {
  const at = css.indexOf(`${sel} {`);
  expect(at, `rule ${sel}`).toBeGreaterThanOrEqual(0);
  return css.slice(at, css.indexOf("}", at));
}

describe("agents.css", () => {
  it("has no colour of its own", () => {
    expect(css).not.toMatch(/#[0-9a-f]{3,8}\b|\brgba?\(|\bhsla?\(|\boklch\(/i);
  });
  it("everything that is pressed on the phone is a finger wide", () => {
    const at = css.indexOf(".kb-agents[data-phone] button.kb-agents__head");
    expect(at).toBeGreaterThan(0);
    const rule = css.slice(css.lastIndexOf("}", at), css.indexOf("}", at));
    for (const c of ["fold", "row", "link", "see"]) expect(rule, c).toContain(`.kb-agents__${c}`);
    for (const c of [".kb-agentstab__back", ".kb-agentstab__large", ".kb-agentsides__btn", ".kb-glance__all", ".kb-glance__ref"]) expect(rule, c).toContain(c);
    expect(rule).toContain("min-height: var(--touch-min)");
    for (const b of [block(".kb-agents__iconbtn"), block(".kb-agents[data-phone] :is(.kb-glance__act, .kb-glance__ref)")]) {
      expect(b).toContain("min-width: var(--touch-min)");
      expect(b).toContain("min-height: var(--touch-min)");
    }
  });
  it("a row keeps its height: each of its two lines is one line, and the second is always there", () => {
    expect(block(".kb-agents__words")).toContain("white-space: nowrap");
    expect(css).toMatch(/\.kb-agents__doing,\s*\.kb-glance__doing \{[^}]*min-height:/);
  });
  it("what an agent says now has its place before it says anything", () => {
    const said = block(".kb-glance__said");
    expect(said).toContain("min-height: 3em");
    expect(said).toContain("-webkit-line-clamp: 2");
  });
  it("an agent that is open larger stands out of the flow, so the terminal keeps its box", () => {
    const large = block(".kb-agentlarge");
    expect(large).toContain("position: absolute");
    expect(large).toContain("inset: 0");
  });
});
