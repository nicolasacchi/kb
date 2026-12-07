import { createElement } from "react";
import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AttentionMark } from "./AttentionMark";
import { StateMark, type StateMarkState } from "./StateMark";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};

const STATES: StateMarkState[] = ["needs", "working", "idle", "ended", "pinned"];
const LABELS: Record<StateMarkState, string> = {
  needs: "needs you",
  working: "working",
  idle: "idle",
  ended: "ended",
  pinned: "pinned",
};
const html = (s: StateMarkState) => renderToString(createElement(StateMark, { state: s }));
// Markup with the state name stripped from class and data attributes: what is
// left is the SHAPE, so two states cannot differ by class name alone.
const shapeOf = (s: StateMarkState) =>
  html(s).replace(/ class="[^"]*"/g, "").replace(/ data-state="[^"]*"/g, "").replace(/ aria-label="[^"]*"/g, "");

describe("StateMark", () => {
  it("is role=img with the right aria-label per state", () => {
    for (const s of STATES) {
      const out = html(s);
      expect(out, s).toContain('role="img"');
      expect(out, s).toContain(`aria-label="${LABELS[s]}"`);
    }
  });

  it("draws a different shape per state, not only a different class", () => {
    for (let i = 0; i < STATES.length; i++) {
      for (let j = i + 1; j < STATES.length; j++) {
        expect(shapeOf(STATES[i]), `${STATES[i]} vs ${STATES[j]}`).not.toBe(shapeOf(STATES[j]));
      }
    }
  });

  it("pinned is the Pin icon at 12; the others are 8px own drawings", () => {
    expect(html("pinned")).toContain('width="12"');
    for (const s of ["needs", "working", "idle", "ended"] as const) expect(html(s)).toContain('viewBox="0 0 8 8"');
  });
});

describe("AttentionMark", () => {
  it("labels and glyph per kind", () => {
    const asks = renderToString(createElement(AttentionMark, { kind: "asks" }));
    const fin = renderToString(createElement(AttentionMark, { kind: "finished" }));
    expect(asks).toContain('aria-label="needs you"');
    expect(fin).toContain('aria-label="finished"');
    expect(asks).not.toBe(fin);
    expect(asks).toContain("kb-attmark--asks");
    expect(fin).toContain("kb-attmark--finished");
  });
});

describe("mark styling", () => {
  const css = fs.readFileSync(new URL("./statemark.css", import.meta.url), "utf8");
  const tsx = [
    fs.readFileSync(new URL("./StateMark.tsx", import.meta.url), "utf8"),
    fs.readFileSync(new URL("./AttentionMark.tsx", import.meta.url), "utf8"),
  ].join("\n");

  it("uses no colour literals, only tokens", () => {
    const literal = /#[0-9a-fA-F]{3,8}\b|\brgba?\(|\bhsla?\(|\boklch\(/;
    expect(css.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(literal);
    expect(tsx).not.toMatch(literal);
    expect(css).toContain("var(--warn)");
    expect(css).toContain("var(--accent)");
    expect(css).toContain("var(--ink-mute)");
  });

  it("gates every animation behind prefers-reduced-motion: no-preference", () => {
    const outside = css.replace(/@media \(prefers-reduced-motion: no-preference\) \{[\s\S]*?\n\}\n/, "");
    // The only `animation:` declarations live inside the gated block.
    expect(outside).not.toMatch(/animation\s*:/);
    expect(css).toMatch(/1\.6s/);
    expect(css).toMatch(/\b2s\b/);
    expect(css).toMatch(/prefers-reduced-motion: reduce\) \{[\s\S]*outline: 2px solid/);
  });
});
