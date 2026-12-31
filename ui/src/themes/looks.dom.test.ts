// @vitest-environment jsdom
// A look that is not in the page's stylesheet: it is worn only once its rule is there, the last wish wins, and the
// next page of this browser has it before it asks for anything.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { THEME_APPLIED_EVENT, applyTheme } from "./apply";
import { LOOKS_STAMP } from "./index.gen";
import { KEPT_KEY, forgetLooksForTest, loadLook, lookReady } from "./looks";
import { lookTokens } from "./lookTokens";
import { previewTheme } from "./preview";

const root = document.documentElement;
const worn = (): string | null => root.getAttribute("data-kbc-theme");
const kept = (): [string, string, Record<string, string>][] => JSON.parse(localStorage.getItem(KEPT_KEY) ?? "[]");
const rule = (family: string): string => document.querySelector(`style[data-kb-look="${family}"]`)?.textContent ?? "";
/// Whether the look on <html> has its rule at each moment it is told.
let bare: string[] = [];
const watch = (): void => {
  const id = worn();
  if (id !== null && !lookReady(id)) bare.push(id);
};

beforeEach(() => {
  localStorage.clear();
  forgetLooksForTest();
  bare = [];
  window.addEventListener(THEME_APPLIED_EVENT, watch);
  applyTheme("dark", "kb-classic");
});
afterEach(() => {
  window.removeEventListener(THEME_APPLIED_EVENT, watch);
  vi.restoreAllMocks();
  expect(bare).toEqual([]);
});

describe("choosing a look that has to be loaded", () => {
  it("keeps the page as it is until the look is here, then wears it with its rule", async () => {
    applyTheme("dark", "dracula");
    expect(worn()).toBe("kb-classic-dark");
    await vi.waitFor(() => expect(worn()).toBe("dracula-dark"));
    expect(rule("dracula")).toContain('html:root[data-kbc-theme="dracula-dark"]{');
    expect(rule("dracula")).toContain('.kbc-scope[data-kbc-theme="dracula-dark"]');
    expect(rule("dracula")).toContain("--bg:#282a36");
    expect(root.hasAttribute("data-kbc-family")).toBe(false);
  });

  it("the appearance changes at once: a light page does not wait in the dark", async () => {
    applyTheme("light", "aurora");
    expect(root.getAttribute("data-theme")).toBe("light");
    expect(worn()).toBe("kb-classic-light");
    await vi.waitFor(() => expect(worn()).toBe("aurora-light"));
  });

  it("the last wish wins, however late an earlier look arrives", async () => {
    applyTheme("dark", "dracula");
    applyTheme("dark", "nord");
    await loadLook("dracula-dark");
    await new Promise((r) => setTimeout(r, 0));
    expect(worn()).toBe("nord");
  });

  it("a look tried is worn and not kept; the choice before it is the way back", async () => {
    previewTheme("dark", "dracula");
    await vi.waitFor(() => expect(worn()).toBe("dracula-dark"));
    await new Promise((r) => setTimeout(r, 0));
    expect(localStorage.getItem(KEPT_KEY)).toBeNull();
    applyTheme("dark", "kb-classic");
    expect(worn()).toBe("kb-classic-dark");
  });

  it("a theme that is not there cannot be loaded, and says so", async () => {
    expect(await loadLook("no-such-look")).toBe(false);
    expect(lookReady("no-such-look")).toBe(false);
  });
});

describe("a family with one look", () => {
  it("has the default stand in on a page of the other kind, and is still named", async () => {
    applyTheme("dark", "dracula");
    await vi.waitFor(() => expect(worn()).toBe("dracula-dark"));
    applyTheme("light", "dracula");
    expect(worn()).toBe("kb-classic-light");
    expect(root.getAttribute("data-kbc-family")).toBe("dracula");
    applyTheme("dark", "dracula");
    expect(worn()).toBe("dracula-dark");
    expect(root.hasAttribute("data-kbc-family")).toBe(false);
  });
});

describe("the next start of a page", () => {
  it("wears the kept look at once: nothing else is painted before it", async () => {
    applyTheme("dark", "dracula");
    await vi.waitFor(() => expect(kept().map(([f]) => f)).toEqual(["dracula"]));
    forgetLooksForTest();
    root.setAttribute("data-kbc-theme", "kb-classic-dark");
    const told: (string | null)[] = [];
    const on = (): void => void told.push(worn());
    window.addEventListener(THEME_APPLIED_EVENT, on);
    applyTheme("dark", "dracula");
    window.removeEventListener(THEME_APPLIED_EVENT, on);
    expect(told).toEqual(["dracula-dark"]);
    expect(rule("dracula")).toContain("--bg:#282a36");
    expect(lookTokens("dracula-dark")!["--bg"]).toBe("#282a36");
  });

  it("a copy of an earlier build is worn, then replaced by this build's colours", async () => {
    localStorage.setItem(KEPT_KEY, JSON.stringify([["dracula", "an-old-stamp", { "dracula-dark": "--bg:#111111;--ink:#eeeeee" }]]));
    applyTheme("dark", "dracula");
    expect(worn()).toBe("dracula-dark");
    expect(rule("dracula")).toContain("--bg:#111111");
    await vi.waitFor(() => expect(kept()[0][1]).toBe(LOOKS_STAMP));
    expect(rule("dracula")).toContain("--bg:#282a36");
  });

  it("what storage holds is written into the page only when it is colours", () => {
    for (const css of ["--bg:#111111}body{display:none", "color:red", "--bg:url(x);}", ""]) {
      localStorage.setItem(KEPT_KEY, JSON.stringify([["dracula", LOOKS_STAMP, { "dracula-dark": css }]]));
      forgetLooksForTest();
      expect(lookReady("dracula-dark"), css).toBe(false);
      expect(rule("dracula")).toBe("");
    }
    localStorage.setItem(KEPT_KEY, JSON.stringify([["dracula", LOOKS_STAMP, { nord: "--bg:#111111" }]]));
    forgetLooksForTest();
    expect(lookReady("nord")).toBe(true);
    expect(rule("dracula")).toBe("");
  });

  it("a few families are kept, the one used last first", async () => {
    for (const f of ["abyss", "basalt", "cavern", "dracula", "ember"]) {
      applyTheme("dark", f);
      await vi.waitFor(() => expect(kept()[0]?.[0]).toBe(f));
    }
    await vi.waitFor(() => expect(kept().map(([f]) => f)).toEqual(["ember", "dracula", "cavern", "basalt"]));
  });

  it("a browser that keeps nothing still wears it", async () => {
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    applyTheme("dark", "dracula");
    await vi.waitFor(() => expect(worn()).toBe("dracula-dark"));
  });

  it("kb's own looks load and keep nothing", () => {
    applyTheme("dark", "nord");
    expect(worn()).toBe("nord");
    expect(localStorage.getItem(KEPT_KEY)).toBeNull();
    expect(document.querySelector("style[data-kb-look]")).toBeNull();
  });
});
