// DK-HUB - the desktop hub rules pinned as source (jsdom has no layout; the measured pins live in
// tests/e2e/spa-desktop-layout-probe.spec.ts and spa-terminals-hub.spec.ts). Node environment on
// purpose, like phoneCss.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");
const desk = read("../../styles/desk/hub.css");
const switcher = read("../../styles/hubSwitcher.css");
const phone = read("../../styles/terminalsHubPhone.css");
const switcherPopover = read("../switcher/switcher.css");
const menu = read("../../../../ui/src/menu.css");

/** The body of the first rule whose selector is exactly `sel` in `scope`. */
function rule(scope: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
  return new RegExp(`(?:^|[},\\s])${esc}\\s*\\{([^}]*)\\}`).exec(scope)?.[1] ?? "";
}

describe("desk/hub.css (DK-HUB)", () => {
  it("lives in the desktop media query and never edits the shared rules", () => {
    expect(desk).toContain("@media (min-width: 861px)");
    expect(desk).not.toContain("max-width: 860px");
    expect(phone).toContain("@media (max-width: 860px)");
  });

  it("every selector is a :root:root one (the cascade convention)", () => {
    const bare = [...desk.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{/g)]
      .map((m) => m[1].trim())
      .filter((sel) => !sel.startsWith("@media"))
      .filter((sel) => !sel.split(",").every((part) => part.trim().startsWith(":root:root")));
    expect(bare).toEqual([]);
  });

  it("Clear ended is pinned to the summary row, never centred over an open group", () => {
    expect(rule(desk, ":root:root .kb-hub__ended-wrap > .kb-hub__clear")).toMatch(/align-self:\s*start/);
  });

  it("the Clear ended icon button keeps a 44 px target on a coarse pointer", () => {
    const at = desk.indexOf("(pointer: coarse)");
    expect(at).toBeGreaterThan(-1);
    expect(rule(desk.slice(at), ":root:root .kb-hub__clear")).toMatch(/min-height:\s*44px/);
  });

  it("does not hide the actions behind hover and never mentions them", () => {
    expect(desk).not.toMatch(/opacity:\s*0\b/);
    expect(desk).not.toContain("kb-hubact");
  });
});

describe("hubSwitcher.css (DK-HUB)", () => {
  it("has no rotated text: the handle is an icon", () => {
    expect(switcher).not.toContain("vertical-rl");
    expect(switcher).not.toContain("writing-mode");
  });

  it("the handle is as wide as the rotated tab it replaced (25 px), so the shell keeps its room", () => {
    expect(rule(switcher, ".kb-hubframe__toggle")).toMatch(/width:\s*25px/);
  });

  it("keeps the class names scrollpin.css selects", () => {
    for (const cls of [".kb-hubframe", ".kb-hubframe__side", ".kb-hubframe__main", ".kb-hubframe__panel"]) {
      expect(switcher).toContain(cls);
    }
  });
});

describe("switcher popover surface (DK-HUB)", () => {
  it("shares Menu's border, radius and padding", () => {
    const m = rule(menu, ".kb-menu__surface");
    for (const decl of [/border:\s*1px solid var\(--rule\)/, /border-radius:\s*var\(--radius-lg\)/, /padding:\s*var\(--pad-1\)/]) {
      expect(m).toMatch(decl);
      expect(switcherPopover).toMatch(decl);
    }
  });
});
