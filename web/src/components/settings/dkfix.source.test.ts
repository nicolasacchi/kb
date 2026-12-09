// DK-FIX: source-text pins for the class rename, the shared history icons
// and the width caps (no jsdom needed; same fs trick as codeDoors.runtime.test).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};
const read = (rel: string): string =>
  fs.readFileSync(decodeURIComponent(new URL(rel, import.meta.url).pathname), "utf8");

describe("DK-FIX source pins", () => {
  it("Preferences fieldset no longer collides with the tab-heading class", () => {
    const src = read("./Preferences.tsx");
    expect(src).toContain("settings__fieldset");
    expect(src).not.toContain("settings__group");
  });

  it("app.css keeps exactly one .settings__group block and defines the fieldset", () => {
    const css = read("../../styles/app.css");
    expect(css.match(/^\.settings__group \{/gm)?.length).toBe(1);
    expect(css).toMatch(/^\.settings__fieldset \{/m);
    expect(css).toMatch(/^\.settings__fieldset > legend \{/m);
  });

  it("caps Settings at 80rem from 1600px", () => {
    const css = read("../../styles/app.css");
    expect(css).toMatch(
      /@media \(min-width: 1600px\) \{\s*\.settings\.kb-page \{\s*max-width: 80rem;/,
    );
  });

  it("caps .history at 60rem", () => {
    const css = read("../../styles/history.css");
    const block = css.match(/^\.history \{[^}]*\}/m)?.[0] ?? "";
    expect(block).toContain("max-width: 60rem");
  });

  it("HistoryTimeline uses the shared icons, no private svg", () => {
    const src = read("../HistoryTimeline.tsx");
    expect(src).not.toContain("<svg");
    expect(src).toContain("<Icon.Doc />");
    expect(src).toContain("<Icon.Search />");
    expect(src).toContain("<Icon.Comment />");
  });
});
