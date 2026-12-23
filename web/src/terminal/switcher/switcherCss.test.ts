// PHUIHUB: the switcher sheet's height and row rules pinned as source (jsdom has no layout).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
const css = fs.readFileSync(decodeURIComponent(new URL("./switcher.css", import.meta.url).pathname), "utf8");
const rule = (sel: string): string => {
  const esc = sel.replace(/[.*+?^${}()|[\]\\#]/g, "\\$&");
  return new RegExp(`(?:^|[},\\s])${esc}\\s*\\{([^}]*)\\}`).exec(css)?.[1] ?? "";
};

describe("switcher sheet rules", () => {
  it("is as tall as its list, capped at 70% of the visible viewport", () => {
    const r = rule("#kb-term-switcher-sheet.kb-sheet");
    expect(r).toMatch(/height:\s*auto/);
    expect(r).toMatch(/max-height:\s*calc\(var\(--kb-term-vvh, 100dvh\) \* 0\.7\)/);
  });
  it("rows are at least 48 px tall", () => {
    expect(rule(".kb-term-switcher--sheet .kb-term-switcher__row")).toMatch(/min-height:\s*48px/);
  });
  it("an open row's Disconnect control is a whole touch target", () => {
    const r = rule(".kb-term-switcher__close");
    expect(r).toMatch(/width:\s*var\(--touch-min\)/);
    expect(r).toMatch(/min-height:\s*var\(--touch-min\)/);
  });
});
