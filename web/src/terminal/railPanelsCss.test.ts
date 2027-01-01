// The right panel's tab bodies and the Commands palette: the boxes that a wrong
// unit or a wrong axis broke, pinned as source (jsdom has no layout).
// Node environment on purpose, like vis2Css.test.ts.

import { describe, expect, it } from "vitest";
import { FLOOR_TEXT, contrastRatio, deriveTheme, type Rgb, type ThemeDef } from "@kb/ui/themes/derive";

// Node's process without Node's typings, which this app does not have.
const { process: proc } = globalThis as unknown as {
  process: { getBuiltinModule(id: "node:fs"): { readFileSync(path: string, enc: "utf8"): string } };
};
const fs = proc.getBuiltinModule("node:fs");
const raw = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const read = (rel: string): string => raw(rel).replace(/\/\*[\s\S]*?\*\//g, "");

/** The body of the first rule whose selector list is exactly `sel`. */
function rule(css: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
  return new RegExp(`(?:^|\\})\\s*${esc}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
}

describe("Files tab fields", () => {
  const css = read("../../../ui/src/sidepanel.css");
  it("a field grows only in a row of tools: in a section, a column, its basis would be a height", () => {
    expect(rule(css, ".kb-panel__section")).toMatch(/flex-direction:\s*column/);
    expect(rule(css, ".kb-panel__field")).toMatch(/min-width:\s*0/);
    expect(rule(css, ".kb-panel__field")).not.toMatch(/flex/);
    expect(rule(css, ".kb-panel__tools > .kb-panel__field")).toMatch(/flex:\s*1 1 8rem/);
  });
});

describe("previews of pictures", () => {
  it.each([
    ["./rail/shared/railLists.css", ".kb-rlist__pic", /height:\s*36px/],
    ["./files/justAttached.css", ".kb-justpic__pic", /height:\s*min\(160px, 20dvh\)/],
    ["./files/justAttached.css", ".kb-justpic__small", /height:\s*var\(--touch-min\)/],
  ])("%s: %s has its height before the picture is there", (file, sel, height) => {
    expect(rule(read(file), sel)).toMatch(height);
    expect(rule(read(file), sel)).toMatch(/overflow:\s*hidden/);
  });

  it("the phone's line is as high as the upload's line that it follows", () => {
    // attach.css: var(--pad-1) and a 1px border around a touch target.
    expect(rule(read("./attach/attach.css"), ".kb-attach")).toMatch(/padding:\s*var\(--pad-1\) var\(--pad-2\);[^}]*border:\s*1px/);
    expect(rule(read("./files/justAttached.css"), ".kb-justpic--line")).toMatch(/padding:\s*var\(--pad-1\);[^}]*border:\s*1px/);
  });

  it("the whole picture is seen", () => {
    expect(read("./files/justAttached.css")).toMatch(/\.kb-justpic__pic img,\s*\.kb-justpic__small img \{[^}]*object-fit:\s*contain/);
  });

  it("the card keeps its height at the foot of the panel: the tab above gives way", () => {
    expect(rule(read("./files/justAttached.css"), ".kb-justpic")).toMatch(/flex:\s*none/);
  });
});

describe("fields in the phone's sheets", () => {
  // iOS zooms the page when a field under 16 px takes the focus.
  it.each([
    ["./files/filesRail.css", '[data-kb-term-layout="phone"] .kb-filesrail .kb-panel__field'],
    ["./rail/conversationRail.css", '[data-kb-term-layout="phone"] .kb-convrail__input'],
    ["./rail/now/nowRail.css", '[data-kb-term-layout="phone"] .kb-nowq2__field'],
    ["./rail/now/nowQueue.css", '[data-kb-term-layout="phone"] .kb-nowq__input'],
    ["./rail/knowledge/knowledge.css", '[data-kb-term-layout="phone"] .kb-know .kb-panel__field'],
    ["./commands/palette/palette.css", '.kb-cmdp--sheet .kb-cmdp__field textarea'],
    ["./hub/LaunchDialog.css", "#kb-launch-sheet .kb-launch__grow::after"],
  ])("%s: %s has the 16 px floor", (file, sel) => {
    const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
    const bodies = [...read(file).matchAll(new RegExp(`${esc}\\s*\\{([^}]*)\\}`, "g"))].map((m) => m[1]);
    expect(bodies.join(";")).toMatch(/font-size:\s*var\(--fs-input\)/);
  });
});

describe("Commands palette borders", () => {
  it("every border is a hairline: a spacing token is no border width", () => {
    const css = read("./commands/palette/palette.css");
    const borders = [...css.matchAll(/[\s;{]border:\s*([^;]+);/g)].map((m) => m[1] ?? "");
    expect(borders.length).toBeGreaterThanOrEqual(5);
    for (const b of borders) expect(b).toMatch(/^(?:1px|var\(--drv-bw, 1px\)) solid var\(--/);
  });
});

describe("Commands sheet's open Search toggle, every theme", () => {
  const { themes } = JSON.parse(raw("../../../crates/kb-code-server/themes/registry.json")) as { themes: ThemeDef[] };
  const token = (body: string, prop: string): string =>
    new RegExp(`(?:^|[\\s;])${prop}:\\s*var\\(--([a-z0-9-]+)\\)\\s*;`).exec(body)?.[1] ?? "";
  const open = rule(read("./commands/palette/palette.css"), '.kb-cmdp__searchtoggle[aria-expanded="true"]');
  const ink = token(open, "color");
  const tint = token(open, "background");
  const sheet = token(rule(read("./phone/drive.css"), ".kb-drive__cmdsheet"), "background");

  it("the theme registry and the three colours are read", () => {
    expect(themes.length).toBeGreaterThan(0);
    for (const t of [ink, tint, sheet]) expect(t).not.toBe("");
  });

  it.each(themes.map((def) => [def.id, def] as const))(`%s: the label is at least ${FLOOR_TEXT}:1 on its tint`, (_id, def) => {
    const { colors, roles } = deriveTheme(def);
    const fg = colors[ink];
    const under = colors[sheet];
    if (!fg || !under) throw new Error(`${def.id}: --${ink} or --${sheet} is no theme colour`);
    let ground: Rgb | undefined = colors[tint];
    if (!ground) {
      // A theme may author the tint as a translucent `rgba()`: it is painted over the sheet.
      const [r, g, b, a] = (/^rgba\(([^)]+)\)$/.exec(roles[tint] ?? "")?.[1] ?? "").split(",").map(Number);
      if (r === undefined || g === undefined || b === undefined || a === undefined) throw new Error(`${def.id}: --${tint} = ${roles[tint]}`);
      ground = { r: r * a + under.r * (1 - a), g: g * a + under.g * (1 - a), b: b * a + under.b * (1 - a) };
    }
    expect(contrastRatio(fg, ground)).toBeGreaterThanOrEqual(FLOOR_TEXT);
  });
});

describe("Conversation tab height", () => {
  const css = read("./rail/conversationRail.css");
  it("on the terminal's page the desktop rail's list fills the panel", () => {
    expect(rule(css, ".view[data-kb-scrollpin] .kb-termshell__rail .kb-convrail")).toMatch(/height:\s*100%/);
    const list = rule(css, ".view[data-kb-scrollpin] .kb-termshell__rail .kb-convrail__scroll");
    expect(list).toMatch(/flex:\s*1 1 auto/);
    expect(list).toMatch(/max-height:\s*none/);
    // Never squeezed to nothing by a tall header.
    expect(list).toMatch(/min-height:\s*min\(/);
  });

  it("the phone's sheet, which has no rail, keeps the list's own limit", () => {
    expect(rule(css, ".kb-convrail__scroll")).toMatch(/max-height:\s*min\(60dvh, 40rem\)/);
  });
});

describe("the Files tab beside the rest of the app", () => {
  it("what is said in a layer has a class of its own: sessions.css has a box named kb-said", () => {
    const own = [...read("./files/said.css").matchAll(/\.(kb-[a-z-]+said[a-z_-]*)/g)].map((m) => m[1]);
    expect(new Set(own)).toEqual(new Set(["kb-layersaid"]));
    expect(raw("../styles/sessions.css")).not.toContain("kb-layersaid");
  });

  it("the tab clips nothing on a phone: its foot stands in the sheet", () => {
    expect(rule(read("./files/filesRail.css"), '[data-kb-term-layout="phone"] .kb-filesrail')).toMatch(/max-width/);
    expect(rule(read("./files/filesRail.css"), '[data-kb-term-layout="phone"] .kb-filesrail')).not.toMatch(/overflow/);
  });
});
