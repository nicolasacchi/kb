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

/** The body of the first rule whose selector is exactly `sel` in `scope`. */
function rule(scope: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
  return new RegExp(`(?:^|[},\\s])${esc}\\s*\\{([^}]*)\\}`).exec(scope)?.[1] ?? "";
}

describe("desk/hub.css (DK-HUB)", () => {
  it("widens the page to 72rem inside the desktop media query, never editing the shared rule", () => {
    expect(desk).toContain("@media (min-width: 861px)");
    expect(rule(desk, ":root:root .kb-hub")).toMatch(/max-width:\s*72rem/);
  });

  it("two columns of rows from 1600px, 28rem minimum", () => {
    const at = desk.indexOf("@media (min-width: 1600px)");
    expect(at).toBeGreaterThan(-1);
    const block = desk.slice(at);
    expect(rule(block, ":root:root .kb-hub__list")).toMatch(/grid-template-columns:\s*repeat\(2, minmax\(28rem, 1fr\)\)/);
  });

  it("every selector is a :root:root one (the cascade convention)", () => {
    const bare = [...desk.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{/g)]
      .map((m) => m[1].trim())
      .filter((sel) => !sel.startsWith("@media"))
      .filter((sel) => !sel.split(",").every((part) => part.trim().startsWith(":root:root")));
    expect(bare).toEqual([]);
  });

  it("contains the hidden file input's overflow (the 1280 horizontal scroll)", () => {
    const entry = rule(desk, ":root:root .kb-hub__head .kb-sendfile-entry--compact");
    expect(entry).toMatch(/position:\s*relative/);
    expect(entry).toMatch(/overflow:\s*clip/);
  });

  it("the Clear ended icon button keeps a 44 px target on a coarse pointer", () => {
    const at = desk.indexOf("(pointer: coarse)");
    expect(at).toBeGreaterThan(-1);
    expect(rule(desk.slice(at), ":root:root .kb-hub__clear")).toMatch(/min-height:\s*44px/);
  });

  it("does not reveal the actions on hover and does not touch the phone rules", () => {
    expect(desk).not.toMatch(/opacity:\s*0\b/);
    expect(desk).not.toContain("kb-hubact");
    expect(desk).not.toContain("max-width: 860px");
    expect(phone).toContain("@media (max-width: 860px)");
  });
});

describe("hubSwitcher.css (DK-HUB)", () => {
  it("has no rotated text: the handle is an icon", () => {
    expect(switcher).not.toContain("vertical-rl");
    expect(switcher).not.toContain("writing-mode");
  });

  it("the rail is a 44 px column", () => {
    expect(rule(switcher, '.kb-hubframe[data-mode="rail"]')).toMatch(/grid-template-columns:\s*44px/);
  });

  it("keeps the class names scrollpin.css selects", () => {
    for (const cls of [".kb-hubframe", ".kb-hubframe__side", ".kb-hubframe__main", ".kb-hubframe__panel"]) {
      expect(switcher).toContain(cls);
    }
  });
});
