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

// The faces actually paint (not tofu, not a synthesised slant or smear). The
// golden is generated ONLY on CI (workflow_dispatch update_snapshots=true) and
// compared tightly: the 2% default would hide the very difference under test.
test("a probe block paints real bold, italic and symbol faces", async ({ page }) => {
  await page.goto(`${BASE}/`);
  await page.evaluate(async () => {
    const family = '"JetBrains Mono", "KB Terminal Symbols", monospace';
    for (const spec of ["400", "700", "italic 400", "italic 700"]) await document.fonts.load(`${spec} 24px "JetBrains Mono"`);
    await document.fonts.load('24px "KB Terminal Symbols"', "\u2500");
    await document.fonts.load('24px "KB Terminal Symbols"', "\uE0A0");
    const box = document.createElement("div");
    box.setAttribute("data-testid", "font-probe");
    box.style.cssText =
      `position:fixed;left:8px;top:8px;z-index:99999;width:560px;padding:8px;background:#101114;color:#e6e6e6;` +
      `font:400 24px/1.3 ${family};white-space:pre;font-synthesis:none;`;
    const line = (css: string, text: string) => {
      const d = document.createElement("div");
      d.style.cssText = css;
      d.textContent = text;
      box.appendChild(d);
    };
    line("", "plain 400  Wm0123");
    line("font-weight:700", "bold  700  Wm0123");
    line("font-style:italic", "italic 400  Wm0123");
    line("font-weight:700;font-style:italic", "bold italic  Wm0123");
    line("", "\u250C\u2500\u252C\u2500\u2510 \u2502\u2588\u2593\u2592\u2591 \u2514\u2500\u2534\u2500\u2518");
    line("", "\uE0A0 main \uE0B0 \uE0B2 \uE0B1");
    document.body.appendChild(box);
  });
  await expect(page.getByTestId("font-probe")).toHaveScreenshot("terminal-faces-probe.png", { maxDiffPixelRatio: 0.002 });
});
