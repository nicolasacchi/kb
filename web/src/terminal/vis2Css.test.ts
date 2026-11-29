// VIS2 — the second visual pass's CSS rules, pinned as source (jsdom has no
// layout; the measured boxes live in tests/e2e/spa-terminal-vis2.spec.ts).
// Node environment on purpose, like terminalCss.test.ts.

import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const read = (rel: string): string => fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

function rule(css: string, sel: string): string {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#>~]/g, "\\$&");
  return new RegExp(`(?:^|\\})\\s*${esc}\\s*\\{([^}]*)\\}`, "m").exec(css)?.[1] ?? "";
}

describe("VIS2 rail tab strip", () => {
  const css = read("./termShell.css");
  it("tabs share the strip: flex 1 1 0, min-width 0, and the strip no longer scrolls sideways", () => {
    const tab = rule(css, ".kb-termshell__tabs > .kb-termshell__tab");
    expect(tab).toMatch(/flex:\s*1 1 0/);
    expect(tab).toMatch(/min-width:\s*0/);
    expect(rule(css, ".kb-termshell__tabs")).not.toMatch(/overflow-x:\s*auto/);
  });

  it("the badge overlays the icon instead of pushing the label", () => {
    const badge = rule(css, ".kb-termshell__badge");
    expect(badge).toMatch(/position:\s*absolute/);
    expect(badge).not.toMatch(/margin-left/);
  });
});

describe("VIS2 Now link, hub actions and header fold", () => {
  it("the Open-in-Board link is a quiet auto-width button pushed right on the header row", () => {
    const link = rule(read("./rail/now/nowRail.css"), ".kb-nowrail__link");
    expect(link).toMatch(/margin-left:\s*auto/);
    expect(link).toMatch(/background:\s*transparent/);
    expect(link).toMatch(/color:\s*var\(--accent\)/);
    expect(link).toMatch(/min-height:\s*28px/);
    expect(link).not.toMatch(/width:\s*100%/);
  });

  it("hub row actions centre on the row; Pin and More are 36 px squares with a tinted pressed state", () => {
    const css = read("./hub/hubActions.css");
    expect(rule(css, ".kb-hubact")).toMatch(/align-items:\s*center/);
    expect(rule(css, ".kb-hubact")).toMatch(/align-self:\s*stretch/);
    const btn = rule(css, ".kb-hubact__btn");
    expect(btn).toMatch(/width:\s*36px/);
    expect(btn).toMatch(/height:\s*36px/);
    const pressed = rule(css, '.kb-hubact__btn[aria-pressed="true"]');
    expect(pressed).toMatch(/border-color:\s*var\(--accent\)/);
    expect(pressed).toMatch(/background:\s*color-mix/);
    const hub = read("../styles/terminalsHub.css");
    expect(rule(hub, ".kb-hub__actions")).toMatch(/align-self:\s*stretch/);
  });

  it("a verb folded into More fills the menu's width", () => {
    expect(rule(read("./terminal.css"), ".kb-term__btn--menu")).toMatch(/align-self:\s*stretch/);
  });

  it("no new colour literals", () => {
    for (const f of ["./termShell.css", "./rail/now/nowRail.css", "./hub/hubActions.css"]) {
      expect(read(f), f).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(/);
    }
  });
});
