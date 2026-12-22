import { createElement } from "react";
import { renderToString } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { AttentionMark } from "./AttentionMark";
import { StateMark, type StateMarkSize, type StateMarkState } from "./StateMark";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};

const STATES: StateMarkState[] = ["needs", "working", "stalled", "idle", "starting", "ended", "pinned"];
const DRAWN = ["needs", "working", "stalled", "idle", "starting", "ended"] as const;
const LABELS: Record<StateMarkState, string> = {
  needs: "needs you",
  working: "working",
  stalled: "stalled",
  idle: "idle",
  starting: "starting",
  ended: "ended",
  pinned: "pinned",
};
const html = (s: StateMarkState, size?: StateMarkSize) => renderToString(createElement(StateMark, { state: s, size }));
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

  it("pinned is the Pin icon at 12; the others are own drawings on a 12-unit grid", () => {
    expect(html("pinned")).toContain('width="12"');
    for (const s of DRAWN) expect(html(s), s).toContain('viewBox="0 0 12 12"');
  });

  it("defaults to the 12px box; md and lg scale the drawing to 16 and 20", () => {
    const sizes: [StateMarkSize | undefined, StateMarkSize, number][] = [
      [undefined, "sm", 12],
      ["sm", "sm", 12],
      ["md", "md", 16],
      ["lg", "lg", 20],
    ];
    for (const s of STATES) {
      for (const [size, tag, px] of sizes) {
        const out = html(s, size);
        expect(out, `${s} ${tag}`).toContain(`data-size="${tag}"`);
        expect(out, `${s} ${tag}`).toContain(`width="${px}" height="${px}"`);
      }
    }
  });

  it("working is a solid disc with a ring; idle is a ring with nothing filled", () => {
    const working = html("working");
    expect(working).toContain("kb-statemark__core");
    expect(working).toContain("kb-statemark__ring");
    expect(html("idle")).not.toContain('fill="currentColor"');
    expect(html("starting")).not.toContain('fill="currentColor"');
    // Stalled fills a half, not a whole disc.
    expect(html("stalled")).toMatch(/<path[^>]*fill="currentColor"/);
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
    expect(css).toMatch(/\.kb-statemark--working \{\s*color: var\(--ok\b/);
  });

  it("gates every animation behind prefers-reduced-motion: no-preference", () => {
    const outside = css.replace(/@media \(prefers-reduced-motion: no-preference\) \{[\s\S]*?\n\}\n/, "");
    // The only `animation:` declarations live inside the gated block.
    expect(outside).not.toMatch(/animation\s*:/);
    expect(css).toMatch(/1\.6s/);
    expect(css).toMatch(/\b2s\b/);
  });

  it("never draws outside its box, still or moving, so it cannot run into the word beside it", () => {
    expect(css.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/outline|box-shadow|overflow:\s*visible/);
    // The needs ring at the pulse's largest scale still fits the 12-unit grid (half of it is 6).
    const ring = /<circle class="kb-statemark__ring"[^>]*>/.exec(html("needs"))?.[0] ?? "";
    const r = Number(/ r="([\d.]+)"/.exec(ring)?.[1]);
    const stroke = Number(/ stroke-width="([\d.]+)"/.exec(ring)?.[1]);
    const pulse = /@keyframes kb-statemark-pulse \{([\s\S]*?)\n\}/.exec(css)?.[1] ?? "";
    const scales = [...pulse.matchAll(/scale\(([\d.]+)\)/g)].map((m) => Number(m[1]));
    expect(scales.length).toBeGreaterThan(0);
    expect((r + stroke / 2) * Math.max(...scales)).toBeLessThanOrEqual(6);
  });

  it("animates needs and working only: a stopped terminal never moves", () => {
    const gated = /@media \(prefers-reduced-motion: no-preference\) \{([\s\S]*?)\n\}\n/.exec(css)?.[1] ?? "";
    const animated = [...gated.matchAll(/\.kb-statemark--([a-z]+)[^{]*\{[^}]*animation\s*:/g)].map((m) => m[1]);
    expect(animated.sort()).toEqual(["needs", "working"]);
  });
});
