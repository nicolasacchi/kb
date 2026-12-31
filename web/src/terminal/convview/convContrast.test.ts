// CVLOOK2 - every dim text the view draws (times, "Worked" rows, chip counts, notes, captions, the
// hint, the footer, tool arguments), every prompt and every coloured text on a tint (file chips, inline
// code, table headers, callouts, diff lines, Confirm, "N failed", a link in a prompt) is at least 4.5:1 against the
// surface it sits on, in every registered theme. The surfaces and the mix percentages are read from the
// stylesheets, and what a theme changes in them from convTheme.ts, so a change to either is measured,
// not assumed.

import { describe, expect, it } from "vitest";
import { lookTokens, type Registry } from "@kb/ui/themes/derive";
import { readTheme } from "../theme";
import { contrastRatio, convThemeVars, mixSrgb, parseColor } from "./convTheme";

const nodeFs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
const here = decodeURIComponent(new URL("./", import.meta.url).pathname);
const css = nodeFs.readFileSync(here + "convview.css", "utf8");
const sheet = (file: string): string => nodeFs.readFileSync(here + file, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const themes = nodeFs.readFileSync(decodeURIComponent(new URL("../../../../ui/src/themes/themes.gen.css", import.meta.url).pathname), "utf8");

const registry = JSON.parse(nodeFs.readFileSync(decodeURIComponent(new URL("../../../../crates/kb-code-server/themes/registry.json", import.meta.url).pathname), "utf8")) as Registry;
/** The looks a page loads when they are chosen; the others are in the sheet. */
const packed = new Map(registry.themes.filter((t) => t.pack).map((t) => [t.id, lookTokens(t)]));
const ids = [...[...themes.matchAll(/html:root\[data-kbc-theme="([^"]+)"\] \{/g)].map((m) => m[1]), ...packed.keys()];

/** What the view's root wears inline in this theme: the colours the terminal gets. */
function varsOf(id: string): Record<string, string> {
  const own = packed.get(id);
  if (own) return convThemeVars(readTheme(null, { getPropertyValue: (name) => own[name] ?? "" }));
  const block = new RegExp(`html:root\\[data-kbc-theme="${id}"\\] \\{([\\s\\S]*?)\\n\\}`).exec(themes);
  expect(block, id).not.toBeNull();
  const token = (name: string): string => new RegExp(`\\s${name}:\\s*([^;]+);`).exec(block![1])?.[1] ?? "";
  return convThemeVars(readTheme(null, { getPropertyValue: token }));
}

/** The view's `--kbcv-<name>` in a theme: `color-mix(in srgb, var(--kbcv-<a>) NN%, var(--kbcv-bg))`, NN itself or a property. */
function painted(name: string, vars: Record<string, string>): [number, number, number] {
  const m = new RegExp(`--kbcv-${name}:\\s*color-mix\\(in srgb, var\\((--kbcv-[a-z]+)\\) (?:(\\d+)%|var\\((--kbcv-[a-z-]+)\\)), var\\(--kbcv-bg\\)\\)`).exec(css);
  expect(m, name).not.toBeNull();
  const share = m![2] ?? /(\d+)%/.exec(vars[m![3]] ?? new RegExp(`${m![3]}:\\s*(\\d+%);`).exec(css)![1])![1];
  return mixSrgb(parseColor(vars[m![1]])!, parseColor(vars["--kbcv-bg"])!, Number(share));
}

/** The rule that hands the tones to what stands on a tint: its selector list. */
const onTint = /\.kb-convview :is\(([^{]*)\) \{\s*--kbcv-ansi-1: var\(--kbcv-tone-1\);/.exec(sheet("convview.css"))?.[1].split(",").map((s) => s.trim()) ?? [];

/** The declarations of the first rule with exactly this selector. */
function rule(file: string, selector: string): string {
  for (const m of sheet(file).matchAll(/([^{}]+)\{([^{}]*)\}/g)) if (m[1].trim() === selector) return m[2];
  throw new Error(`${file}: no rule for ${selector}`);
}

/** Texts in a terminal colour on a tint of the ink: the rule that says both, or the ground's own. */
const TINTED: ReadonlyArray<readonly [file: string, text: string, ground: string, holder: string]> = [
  ["convview.css", ".kb-convview__item .kb-convview__chip", ".kb-convview__item .kb-convview__chip", ".kb-convview__item .kb-convview__chip"],
  ["convMarkdown.css", ".kb-cvmd__icode", ".kb-cvmd__icode", ".kb-cvmd__icode"],
  ["convMarkdown.css", ".kb-cvmd__th", ".kb-cvmd__th", ".kb-cvmd__table"],
  ["convMarkdown.css", '.kb-cvmd__runstatus[data-phase="failed"]', ".kb-cvmd__codebox", ".kb-cvmd__codebox"],
  ["convview.css", ".kb-convview__work-failed", ".kb-convview__work", ".kb-convview__work"],
  ["convview.css", ".kb-convview__raw--err", ".kb-convview__raw", ".kb-convview__raw"],
];

describe("contrastRatio", () => {
  it("is the WCAG ratio", () => {
    expect(contrastRatio("#000000", "#ffffff")).toBeCloseTo(21, 5);
    expect(contrastRatio("#777", "#777")).toBeCloseTo(1, 5);
    expect(contrastRatio("nope", "#fff")).toBe(0);
  });
});

describe("dim text contrast", () => {
  it("measures every registered theme", () => {
    expect(ids.length).toBeGreaterThan(0);
    for (const t of registry.themes) expect(ids).toContain(t.id);
  });

  it.each(ids)("the dim ink and a prompt on its band hold 4.5:1 in %s", (id) => {
    const vars = varsOf(id);
    const dim = painted("dim", vars);
    for (const [name, surface] of [["bg", vars["--kbcv-bg"]], ...["tint", "zebra", "band"].map((n) => [n, painted(n, vars)] as const)] as const) {
      expect(contrastRatio(dim, surface), `dim on ${name}`).toBeGreaterThanOrEqual(4.5);
    }
    expect(contrastRatio(vars["--kbcv-ansi-15"], painted("band", vars)), "prompt on band").toBeGreaterThanOrEqual(4.5);
  });

  it.each(ids)("coloured text on a tint holds 4.5:1 in %s", (id) => {
    const vars = varsOf(id);
    const tone = (slot: string): string => vars[`--kbcv-tone-${slot}`] ?? vars[`--kbcv-ansi-${slot}`];
    for (const [file, text, ground, holder] of TINTED) {
      expect(onTint).toContain(holder);
      const slot = /(?:^|\s)color:\s*var\(--kbcv-ansi-(\d+)\)/.exec(rule(file, text))![1];
      const tint = /background:\s*var\(--kbcv-(tint(?:-2)?)\)/.exec(rule(file, ground))![1];
      expect(contrastRatio(tone(slot), painted(tint, vars)), text).toBeGreaterThanOrEqual(4.5);
    }
    // A callout's title wears the colour its ground is mixed from; its body holds text, secondary text and links.
    expect(onTint).toContain(".kb-cvmd__callout");
    expect(rule("convDirective.css", ".kb-cvmd__callout")).toMatch(/background:\s*color-mix\(in srgb, var\(--cvmd-tone\) var\(--kbcv-callout-mix\), transparent\)/);
    const share = Number.parseInt(vars["--kbcv-callout-mix"] ?? /--kbcv-callout-mix:\s*(\d+%);/.exec(css)![1], 10);
    const body = { text: parseColor(vars["--kbcv-fg"])!, dim: painted("dim", vars), link: parseColor(tone("4"))! };
    const slots = [...sheet("convDirective.css").matchAll(/--cvmd-tone:\s*var\(--kbcv-ansi-(\d+)\)/g)].map((m) => m[1]);
    expect(slots.length).toBeGreaterThan(1);
    for (const slot of slots) {
      const title = parseColor(tone(slot))!;
      const ground = mixSrgb(title, parseColor(vars["--kbcv-bg"])!, share);
      for (const [name, text] of Object.entries({ title, ...body })) expect(contrastRatio(text, ground), `callout ${slot} ${name}`).toBeGreaterThanOrEqual(4.5);
    }
    // A diff line on its own tint, over the tinted box it is in.
    for (const [line, name, slot, own] of [["add", "--kbcv-diff-add", "2", "tone-2"], ["del", "--kbcv-diff-del", "1", "tone-1"]] as const) {
      const body = rule("convview.css", `.kb-cvdiff__l--${line}`);
      expect(body).toContain(`color: var(${name});`);
      expect(css).toContain(`${name}: var(--kbcv-${own});`);
      const pct = Number(new RegExp(`background:\\s*color-mix\\(in srgb, var\\(--kbcv-ansi-${slot}\\) (\\d+)%, transparent\\)`).exec(body)![1]);
      const ground = mixSrgb(parseColor(tone(slot))!, painted("tint", vars), pct);
      expect(contrastRatio(vars[name] ?? tone(slot), ground), `diff ${line}`).toBeGreaterThanOrEqual(4.5);
    }
    // Confirm, on the armed Run button.
    const armed = rule("convMarkdown.css", ".kb-cvmd__run[data-armed]");
    expect(armed).toContain("color: var(--kbcv-armed);");
    expect(armed).toContain("background: var(--kbcv-tint-2);");
    expect(css).toContain("--kbcv-armed: var(--kbcv-accent);");
    expect(contrastRatio(vars["--kbcv-armed"] ?? vars["--kbcv-accent"], painted("tint-2", vars)), "Confirm").toBeGreaterThanOrEqual(4.5);
    // A link in a striped table row.
    expect(rule("convMarkdown.css", ".kb-cvmd__table tbody tr:nth-child(even)")).toContain("background: var(--kbcv-zebra);");
    expect(contrastRatio(tone("4"), painted("zebra", vars)), "link on a stripe").toBeGreaterThanOrEqual(4.5);
    // A link in a prompt.
    expect(onTint).toContain(".kb-convview__turn--human");
    expect(contrastRatio(tone("4"), painted("band", vars)), "link on band").toBeGreaterThanOrEqual(4.5);
  });

  it("the default themes keep the stylesheet's own shares and colours, but for the light one's diff lines and Confirm", () => {
    const changed = (id: string): string[] => Object.keys(varsOf(id)).filter((k) => !/^--kbcv-(?:bg|fg|accent|sel|ansi-\d+)$/.test(k)).sort();
    expect(changed("kbc-dark")).toEqual([]);
    expect(changed("kbc-light")).toEqual(["--kbcv-armed", "--kbcv-diff-add", "--kbcv-diff-del"]);
  });

  it("the captions, footer, notes and chip counts all use the dim token", () => {
    for (const sel of [".kb-convview__caption", ".kb-convview__footer", ".kb-convview__note", ".kb-convview__count", ".kb-convview__pics", ".kb-convview__hintcap"]) {
      const block = new RegExp(`(?:^|\\})\\s*${sel.replace(/\./g, "\\.")}\\s*\\{([^}]*)\\}`).exec(css.replace(/\/\*[\s\S]*?\*\//g, ""));
      if (!block) continue;
      expect(block[1], sel).toMatch(/color:\s*var\(--kbcv-dim\)/);
    }
  });
});
