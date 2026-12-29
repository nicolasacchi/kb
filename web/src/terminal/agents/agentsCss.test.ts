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
    expect(block(".kb-agents[data-phone] :is(.kb-agents__head, .kb-agents__fold, .kb-agents__row, .kb-agents__link)")).toContain("min-height: var(--touch-min)");
    const icon = block(".kb-agents__iconbtn");
    expect(icon).toContain("min-width: var(--touch-min)");
    expect(icon).toContain("min-height: var(--touch-min)");
  });
  it("a row keeps its height: one line each, and the figures' line is always there", () => {
    expect(block(".kb-agents__row > span")).toContain("white-space: nowrap");
    expect(block(".kb-agents__figures")).toContain("min-height:");
  });
  it("an agent that is open larger stands out of the flow, so the terminal keeps its box", () => {
    const large = block(".kb-agentlarge");
    expect(large).toContain("position: absolute");
    expect(large).toContain("inset: 0");
  });
  it("the open list leaves the conversation at least a part of the view, and scrolls by itself", () => {
    expect(block(".kb-convview__body > .kb-agents")).toContain("max-height: 55%");
    expect(block(".kb-agents__panel")).toContain("overflow-y: auto");
  });
});
