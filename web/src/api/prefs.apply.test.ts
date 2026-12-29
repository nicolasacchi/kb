// @vitest-environment jsdom
// OL F2 — applyPrefs drives the shared kbc-theme/1 engine: <html> carries
// exactly the attributes the generated CSS selects on, density stays kb's own
// CSS var, and the retired inline --accent is cleared.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { DEFAULT_PREFS, DENSITY_SCALE, applyPrefs, followOtherTabs, type Prefs } from "./prefs";

const root = () => document.documentElement;

beforeEach(() => {
  for (const a of ["data-theme", "data-kbc-theme"]) root().removeAttribute(a);
  root().removeAttribute("style");
});

const prefs = (over: Partial<Prefs>): Prefs => ({ ...DEFAULT_PREFS, ...over });

describe("applyPrefs", () => {
  it("sets the appearance, the resolved kb-classic member and color-scheme", () => {
    applyPrefs(prefs({ theme: "light" }));
    expect(root().getAttribute("data-theme")).toBe("light");
    expect(root().getAttribute("data-kbc-theme")).toBe("kb-classic-light");
    expect(root().style.colorScheme).toBe("light");
    applyPrefs(prefs({ theme: "dark" }));
    expect(root().getAttribute("data-kbc-theme")).toBe("kb-classic-dark");
  });

  it("follows the chosen family", () => {
    applyPrefs(prefs({ theme: "dark", themeFamily: "nord" }));
    expect(root().getAttribute("data-kbc-theme")).toBe("nord");
  });

  it("system sets data-theme=system and an open color-scheme", () => {
    applyPrefs(prefs({ theme: "system" }));
    expect(root().getAttribute("data-theme")).toBe("system");
    expect(root().style.colorScheme).toBe("light dark");
  });

  it("writes the density scale and clears a leftover inline --accent", () => {
    root().style.setProperty("--accent", "#123456");
    applyPrefs(prefs({ density: "compact" }));
    expect(root().style.getPropertyValue("--density")).toBe(String(DENSITY_SCALE.compact));
    expect(root().style.getPropertyValue("--accent")).toBe("");
  });
});

describe("another tab of the browser", () => {
  let undo = (): void => {};
  let applied = 0;
  const count = (): void => void (applied += 1);
  /** What the other tab does: it writes, and only this tab hears `storage`. */
  const otherTab = (over: Partial<Prefs>, key: string | null = "kb:prefs"): void => {
    localStorage.setItem("kb:prefs", JSON.stringify(prefs(over)));
    window.dispatchEvent(new StorageEvent("storage", { key }));
  };

  beforeEach(() => {
    applyPrefs(prefs({ theme: "dark" }));
    undo = followOtherTabs();
    applied = 0;
    window.addEventListener(THEME_APPLIED_EVENT, count);
  });
  afterEach(() => {
    undo();
    window.removeEventListener(THEME_APPLIED_EVENT, count);
    localStorage.clear();
  });

  it("changes the theme, the palette or the density: this page follows, and its terminals hear it", () => {
    otherTab({ theme: "light" });
    expect(root().getAttribute("data-kbc-theme")).toBe("kb-classic-light");
    otherTab({ theme: "light", themeFamily: "nord" });
    expect(root().getAttribute("data-kbc-theme")).toBe("nord-light");
    otherTab({ theme: "light", themeFamily: "nord", density: "compact" });
    expect(root().style.getPropertyValue("--density")).toBe(String(DENSITY_SCALE.compact));
    expect(applied).toBe(3);
  });

  it("keeps another preference: nothing is painted again", () => {
    otherTab({ theme: "dark", lastKb: "notes" });
    otherTab({ theme: "dark", recentTermCwds: ["/work/demo"] });
    window.dispatchEvent(new StorageEvent("storage", { key: "kb-term-labels" }));
    expect(applied).toBe(0);
  });

  it("clears the storage: the defaults are painted, once", () => {
    applyPrefs(prefs({ theme: "light" }));
    applied = 0;
    localStorage.clear();
    window.dispatchEvent(new StorageEvent("storage", { key: null }));
    window.dispatchEvent(new StorageEvent("storage", { key: null }));
    expect(root().getAttribute("data-kbc-theme")).toBe("kb-classic-dark");
    expect(applied).toBe(1);
  });
});
