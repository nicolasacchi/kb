import { readFileSync } from "node:fs";
import { FLOOR_TEXT, contrastRatio, deriveTheme, parseHex, type ThemeDef } from "@kb/ui/themes/derive";
import { describe, expect, it } from "vitest";

// The chosen verdict in the desktop Room header is a solid accent button. Its label keeps the ink of that
// ground while it is hovered, pressed or focused, and reads there in every registered theme.
const read = (rel: string): string => readFileSync(new URL(rel, import.meta.url), "utf8");
const registry = JSON.parse(read("../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };

const BTN = ".kbc-verdict__btn";
const CHOSEN = [BTN, ".is-active", '[aria-pressed="true"]'];
const STATES = { "at rest": [], hovered: [":hover"], pressed: [":hover", ":active"], focused: [":focus", ":focus-visible"] };
const SIMPLE = /:not\([^()]*\)|::?[\w-]+|\.[\w-]+|\[[^\]]+\]/g;

/** The verdict button's rules on the desktop, weakest first; equal weights keep the order main.tsx loads them in. */
const rules = [read("./reviews.css"), read("./desk/review-room.css")]
  .flatMap((css) => [...css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{};]+)\{([^{}]*)\}/g)])
  .flatMap((m) =>
    m[1].split(/,(?![^()]*\))/).map((sel) => ({
      own: sel.slice(sel.lastIndexOf(BTN)).match(SIMPLE) ?? [],
      // A `:not()` list weighs as much as one class, like every other simple selector here.
      weight: (sel.match(SIMPLE) ?? []).length,
      body: m[2],
    })),
  )
  .filter((r) => r.own[0] === BTN)
  .sort((a, b) => a.weight - b.weight);

function won(prop: string, element: readonly string[]): string | undefined {
  const holds = (x: string): boolean =>
    x.startsWith(":not(") ? !x.slice(5, -1).split(",").some((arg) => element.includes(arg.trim())) : element.includes(x);
  let value: string | undefined;
  for (const r of rules) {
    if (r.own.every(holds)) value = new RegExp(`(?:^|[\\s;])${prop}:\\s*([^;]+);`).exec(r.body)?.[1] ?? value;
  }
  return value;
}

describe("the chosen verdict button", () => {
  it.each(Object.entries(STATES))("keeps its ground and its ink %s", (_name, state) => {
    expect(won("background", [...CHOSEN, ...state])).toBe("var(--accent)");
    expect(won("color", [...CHOSEN, ...state])).toBe("var(--bg)");
  });

  it("still answers the pointer when it is not the chosen one", () => {
    expect(won("color", [BTN])).toBe("var(--accent-soft)");
    expect(won("color", [BTN, ":hover"])).toBe("var(--ink)");
  });

  it.each(registry.themes.map((def) => [def.id, def] as const))("%s: --bg reads on --accent", (_id, def) => {
    const { roles } = deriveTheme(def);
    expect(contrastRatio(parseHex(roles.bg), parseHex(roles.accent))).toBeGreaterThanOrEqual(FLOOR_TEXT);
  });
});
