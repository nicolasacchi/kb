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
const html = (s: StateMarkState, size?: StateMarkSize, still?: boolean) =>
  renderToString(createElement(StateMark, { state: s, size, still }));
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

  it("defaults to the 12px box and names no size; md and lg name theirs and scale the drawing to 16 and 20", () => {
    const sizes: [StateMarkSize | undefined, StateMarkSize | null, number][] = [
      [undefined, null, 12],
      ["sm", null, 12],
      ["md", "md", 16],
      ["lg", "lg", 20],
    ];
    for (const s of STATES) {
      for (const [size, tag, px] of sizes) {
        const out = html(s, size);
        expect(/data-size="(\w+)"/.exec(out)?.[1] ?? null, `${s} ${tag}`).toBe(tag);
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

  it("still marks the same drawing as not to be moved, and only when asked", () => {
    for (const s of STATES) {
      expect(html(s), s).not.toContain("data-still");
      expect(html(s, undefined, true), s).toContain('data-still="true"');
      expect(html(s, undefined, true).replace(' data-still="true"', ""), s).toBe(html(s));
    }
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
  });

  // The rules that move something: [state, selector, keyframes name, iteration seconds].
  const gatedBlock = /@media \(prefers-reduced-motion: no-preference\) \{([\s\S]*?)\n\}\n/.exec(css)?.[1] ?? "";
  const moving = [...gatedBlock.matchAll(/(\.kb-statemark--([a-z]+)[^{]*?)\s*\{[^}]*animation:\s*([\w-]+) ([\d.]+)s ([\w-]+) infinite/g)].map(
    (m) => ({ selector: m[1] ?? "", state: m[2] as StateMarkState, name: m[3] ?? "", seconds: Number(m[4]), easing: m[5] }),
  );
  const keyframes = (name: string): string => new RegExp(`@keyframes ${name} \\{([\\s\\S]*?)\\n\\}`).exec(css)?.[1] ?? "";

  it("moves whole svg boxes by transform and opacity only, so the compositor can run it", () => {
    expect(moving.map((m) => m.state).sort()).toEqual(["needs", "working"]);
    for (const m of moving) {
      // The target is a direct child of the mark: the svg root itself, never a shape inside a drawing.
      const target = /> ([.\w-]+)$/.exec(m.selector)?.[1] ?? "";
      const out = html(m.state);
      if (target.startsWith(".")) {
        const cls = target.slice(1);
        expect(out, m.selector).toMatch(new RegExp(`<svg[^>]*class="${cls}"`));
        expect(out, m.selector).not.toMatch(new RegExp(`<(?!svg)[a-z]+[^>]*class="${cls}"`));
      } else {
        expect(target, m.selector).toBe("svg");
      }
      const props = [...keyframes(m.name).matchAll(/^\s*([a-z-]+):/gm)].map((p) => p[1]);
      expect(props.length, m.name).toBeGreaterThan(0);
      for (const p of props) expect(["transform", "opacity", "animation-timing-function"], `${m.name} ${p}`).toContain(p);
    }
    expect(css.replace(/\/\*[\s\S]*?\*\//g, "")).not.toMatch(/transform-box|will-change/);
  });

  it("a mark asked to keep still is not moved", () => {
    for (const m of moving) expect(m.selector).toContain(":not([data-still])");
  });

  it("keeps the 1.6s pulse and the 2s turn, many to one long iteration (the page is woken at each iteration end)", () => {
    const pulse = moving.find((m) => m.state === "needs");
    const orbit = moving.find((m) => m.state === "working");
    expect(pulse?.easing).toBe("linear");
    expect(orbit?.easing).toBe("linear");

    // The pulse: evenly spaced starts, each cycle ending just before the next start.
    const lists = [...keyframes(pulse?.name ?? "").matchAll(/((?:[\d.]+%,?\s*)+)\{([^}]*)\}/g)].map((m) => ({
      at: [...(m[1] ?? "").matchAll(/([\d.]+)%/g)].map((p) => Number(p[1])),
      body: m[2] ?? "",
    }));
    const starts = lists.find((l) => l.at[0] === 0)?.at ?? [];
    const ends = lists.find((l) => l.at.includes(100));
    const n = starts.length;
    expect(n).toBeGreaterThan(1);
    expect((pulse?.seconds ?? 0) / n).toBeCloseTo(1.6, 6);
    expect(starts).toEqual(Array.from({ length: n }, (_, k) => (k * 100) / n));
    expect(lists.find((l) => l.at[0] === 0)?.body).toContain("ease-out");
    expect(ends?.body).toContain("step-end");
    expect(ends?.at.length).toBe(n + 1);
    for (let k = 0; k < n; k++) {
      const hold = ((k + 1) * 100) / n - (ends?.at[k] ?? 0);
      expect(hold, `cycle ${k}`).toBeGreaterThan(0);
      expect(hold, `cycle ${k}`).toBeLessThan(0.05);
    }

    // The orbit: whole turns only, one every 2s.
    const deg = [...keyframes(orbit?.name ?? "").matchAll(/rotate\(([\d.]+)deg\)/g)].map((m) => Number(m[1]));
    const turns = (Math.max(...deg) - Math.min(...deg)) / 360;
    expect(Number.isInteger(turns)).toBe(true);
    expect((orbit?.seconds ?? 0) / turns).toBeCloseTo(2, 6);

    // Long iterations: at most a wake-up every half minute per animation.
    for (const m of moving) expect(m.seconds, m.name).toBeGreaterThanOrEqual(30);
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
