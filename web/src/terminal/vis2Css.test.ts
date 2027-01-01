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
  const css = read("../../../ui/src/sidepanel.css");
  it("tabs share the strip: flex 1 1 0, the terminal's at least 24 px each beside the open one's name, and the strip no longer scrolls sideways", () => {
    const tab = rule(css, ".kb-panel__tabs > .kb-panel__tab");
    expect(tab).toMatch(/flex:\s*1 1 0/);
    expect(tab).toMatch(/min-width:\s*0/);
    const tight = ".kb-panel__tabs[data-tight]";
    expect(rule(css, `${tight} > .kb-panel__tab`)).toMatch(/min-width:\s*24px/);
    expect(rule(css, `${tight} > .kb-panel__tab[aria-selected="true"]`)).toMatch(/flex:\s*0 1 auto/);
    expect(read("./termShell.css")).toMatch(/--term-rail-w:\s*300px;/);
    expect(rule(css, ".kb-panel__tabs")).not.toMatch(/overflow-x:\s*auto/);
  });

  it("the badge is out of flow instead of pushing the icon", () => {
    const badge = rule(css, ".kb-panel__badge");
    expect(badge).toMatch(/position:\s*absolute/);
    expect(badge).not.toMatch(/margin-left/);
  });
});

describe("Now rows, hub actions and header fold", () => {
  it("a session's row has one height, whatever its second line says, and cuts its two texts", () => {
    const css = read("./rail/now/nowRail.css");
    expect(rule(css, ".kb-nowrail__sib")).toMatch(/[^-]height:\s*var\(--sib-h\)/);
    expect(css).toMatch(/\}\s*\.kb-nowrail__sibwhat \{[^}]*color:\s*var\(--ink-mute\)/);
    expect(css).toMatch(/\.kb-nowrail__sibtitle,\s*\.kb-nowrail__sibwhat \{[^}]*white-space:\s*nowrap/);
    expect(rule(css, ".kb-nowq2__line .kb-nowq2__quiet")).toMatch(/white-space:\s*nowrap/);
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
    for (const f of ["../../../ui/src/sidepanel.css", "./termShell.css", "./rail/now/nowRail.css", "./hub/hubActions.css"]) {
      expect(read(f), f).not.toMatch(/#[0-9a-fA-F]{3,8}\b|rgba?\(/);
    }
  });
});
