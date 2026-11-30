import { test, expect } from "@playwright/test";
import { BASE } from "./helpers";

// BFONT — the terminal faces load in a real browser, are served as woff2, and
// leave the terminal cell unchanged. Self-contained: it needs no terminal, only
// the SPA origin and the document's FontFaceSet (the same calls the font gate
// in web/src/terminal/fonts.ts makes).

const LOADS: Array<{ font: string; text?: string; file: RegExp }> = [
  { font: '700 14px "JetBrains Mono"', file: /JetBrainsMono-700-normal-latin\.woff2$/ },
  { font: 'italic 400 14px "JetBrains Mono"', file: /JetBrainsMono-400-italic-latin\.woff2$/ },
  { font: 'italic 700 14px "JetBrains Mono"', file: /JetBrainsMono-700-italic-latin\.woff2$/ },
  { font: '400 14px "KB Terminal Symbols"', text: "\u2500", file: /KbTermSymbols-box\.woff2$/ },
  { font: '400 14px "KB Terminal Symbols"', text: "\uE0A0", file: /KbTermSymbols-powerline\.woff2$/ },
];

test("the bold, italic and symbol faces load as woff2 and each load resolves non-empty", async ({ page }) => {
  const responses: Array<{ url: string; status: number; type: string }> = [];
  page.on("response", (r) => {
    if (/\/fonts\/(JetBrainsMono-(700-normal|400-italic|700-italic)-latin|KbTermSymbols-[a-z-]+)\.woff2$/.test(r.url())) {
      responses.push({ url: r.url(), status: r.status(), type: r.headers()["content-type"] ?? "" });
    }
  });
  await page.goto(`${BASE}/`);
  const counts = await page.evaluate(async (loads) => {
    const out: number[] = [];
    for (const l of loads) {
      const faces = l.text === undefined ? await document.fonts.load(l.font) : await document.fonts.load(l.font, l.text);
      out.push(faces.length);
    }
    return out;
  }, LOADS.map(({ font, text }) => ({ font, text })));
  expect(counts.every((n) => n > 0), JSON.stringify(counts)).toBe(true);
  for (const l of LOADS) {
    const hit = responses.find((r) => l.file.test(r.url));
    expect(hit, `${l.file} requested: ${JSON.stringify(responses)}`).toBeTruthy();
    expect(hit?.status).toBe(200);
    expect(hit?.type).toContain("woff2");
  }
});

test("the cell is unchanged across weights and styles (20 x W probe at 100px)", async ({ page }) => {
  await page.goto(`${BASE}/`);
  const widths = await page.evaluate(async () => {
    const family = '"JetBrains Mono", "KB Terminal Symbols", monospace';
    const combos: Array<[string, string]> = [
      ["400", "normal"],
      ["700", "normal"],
      ["400", "italic"],
      ["700", "italic"],
    ];
    for (const [w, s] of combos) await document.fonts.load(`${s} ${w} 100px "JetBrains Mono"`);
    await document.fonts.load('100px "KB Terminal Symbols"', "\u2500");
    const measure = (text: string, weight: string, style: string): number => {
      const el = document.createElement("span");
      el.setAttribute("aria-hidden", "true");
      const s = el.style;
      s.position = "absolute";
      s.visibility = "hidden";
      s.whiteSpace = "pre";
      s.letterSpacing = "normal";
      s.lineHeight = "normal";
      s.fontFamily = family;
      s.fontSize = "100px";
      s.fontWeight = weight;
      s.fontStyle = style;
      el.textContent = text.repeat(20);
      document.body.appendChild(el);
      const w = el.getBoundingClientRect().width / 20 / 100;
      el.remove();
      return w;
    };
    return {
      faces: combos.map(([w, s]) => ({ w, s, cell: measure("W", w, s) })),
      box: measure("\u2500", "400", "normal"),
      boxBold: measure("\u2500", "700", "normal"),
    };
  });
  const base = widths.faces[0].cell;
  expect(base).toBeGreaterThan(0.55);
  expect(base).toBeLessThan(0.65);
  for (const f of widths.faces) expect(Math.abs(f.cell - base), JSON.stringify(widths)).toBeLessThan(0.005);
  expect(Math.abs(widths.box - base), JSON.stringify(widths)).toBeLessThan(0.005);
  expect(Math.abs(widths.boxBold - base), JSON.stringify(widths)).toBeLessThan(0.005);
});
