// @vitest-environment jsdom
// What a terminal is drawn in: the setting, one terminal against it, and the theme that comes out.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { KEPT_KEY, forgetLooksForTest, loadLook } from "@kb/ui/themes/looks";
import { TERMINAL_TOKENS } from "@kb/ui/themes/terminal.gen";
import {
  COLOURS_KEY,
  DEFAULT_COLOURS,
  LOOKS_KEY,
  MAX_LOOKS,
  resetTermStylesForTest,
  setTerminalColours,
  setTerminalKind,
  styleThemeId,
  terminalColours,
  terminalKind,
  terminalTheme,
  terminalThemeId,
  xtermTheme,
} from "./termStyles";

const page = (id: string): void => document.documentElement.setAttribute("data-kbc-theme", id);
const system = (light: boolean): void => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: light && query.includes("light"), addEventListener: () => undefined }));
};
const stored = (key: string): unknown => JSON.parse(localStorage.getItem(key) ?? "null");

let raised = 0;
const count = (): void => void (raised += 1);

beforeEach(() => {
  localStorage.clear();
  resetTermStylesForTest();
  page("kb-classic-dark");
  raised = 0;
  window.addEventListener(THEME_APPLIED_EVENT, count);
});
afterEach(() => {
  window.removeEventListener(THEME_APPLIED_EVENT, count);
  document.documentElement.removeAttribute("data-kbc-theme");
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("nothing chosen", () => {
  it("a terminal wears the app's theme, whichever that is", () => {
    for (const id of ["kb-classic-dark", "rose-pine-dawn", "github-dark-dimmed"]) {
      page(id);
      expect(terminalThemeId("a")).toEqual({ id, other: false });
      expect(terminalTheme("a").background).toBe(TERMINAL_TOKENS[id]["--bg"]);
    }
    expect(terminalKind("a")).toBe("dark");
    page("github-light");
    expect(terminalKind("a")).toBe("light");
  });

  it("a page without a theme of ours has a kind and its own tokens", () => {
    document.documentElement.removeAttribute("data-kbc-theme");
    expect(terminalThemeId("a")).toEqual({ id: null, other: false });
    expect(terminalKind("a")).toBe("dark");
  });
});

describe("the setting", () => {
  it("light or dark, and a style for each, are kept apart", () => {
    setTerminalColours({ mode: "light", light: "solarized" });
    expect(terminalThemeId("a")).toEqual({ id: "solarized-light", other: true });
    setTerminalColours({ mode: "dark" });
    expect(terminalThemeId("a")).toEqual({ id: "kb-classic-dark", other: false });
    setTerminalColours({ dark: "modus" });
    expect(terminalThemeId("a")).toEqual({ id: "modus-vivendi", other: true });
    expect(terminalColours()).toEqual({ mode: "dark", light: "solarized", dark: "modus" });
    expect(raised).toBe(3);
  });

  it("the app's style in a terminal of the other kind is the other half of its family", () => {
    page("tokyo-night");
    setTerminalColours({ mode: "light" });
    expect(terminalThemeId("a")).toEqual({ id: "tokyo-night-day", other: true });
    // Two dark halves in one family: the page's own stands for dark.
    page("github-dark-dimmed");
    expect(styleThemeId("app", "light")).toBe("github-light");
    expect(styleThemeId("app", "dark")).toBe("github-dark-dimmed");
    expect(styleThemeId("github", "dark")).toBe("github-dark");
  });

  it("follows the system, whatever the app wears", () => {
    system(true);
    setTerminalColours({ mode: "system" });
    expect(terminalKind("a")).toBe("light");
    system(false);
    expect(terminalKind("a")).toBe("dark");
  });

  it("back at the defaults, nothing is stored", () => {
    setTerminalColours({ mode: "light" });
    expect(stored(COLOURS_KEY)).toEqual({ mode: "light", light: "app", dark: "app" });
    setTerminalColours({ mode: "app" });
    expect(localStorage.getItem(COLOURS_KEY)).toBeNull();
  });

  it("a stored value this build does not know is the default, part by part", () => {
    localStorage.setItem(COLOURS_KEY, JSON.stringify({ mode: "dark", light: "from-a-newer-build", dark: "gruvbox" }));
    expect(terminalColours()).toEqual({ mode: "dark", light: "app", dark: "gruvbox" });
    for (const bad of ["{", "[]", "7", "null"]) {
      localStorage.setItem(COLOURS_KEY, bad);
      resetTermStylesForTest();
      expect(terminalColours()).toEqual(DEFAULT_COLOURS);
    }
  });
});

describe("a look that is not in the page's stylesheet", () => {
  it("the app's default is worn until it is loaded, then the terminals are told once", async () => {
    forgetLooksForTest();
    setTerminalColours({ dark: "dracula" });
    raised = 0;
    expect(terminalThemeId("a").id).toBe("kb-classic-dark");
    expect(terminalThemeId("b").id).toBe("kb-classic-dark");
    await vi.waitFor(() => expect(raised).toBe(1));
    expect(terminalThemeId("a")).toEqual({ id: "dracula-dark", other: true });
    expect(xtermTheme("dracula-dark").background).toBe("#282a36");
    // The next page of this browser has it at once.
    forgetLooksForTest();
    expect(terminalThemeId("a").id).toBe("dracula-dark");
  });

  it("one the page had loaded before it was chosen here is kept for the next page all the same", async () => {
    forgetLooksForTest();
    localStorage.removeItem(KEPT_KEY);
    await loadLook("dracula-dark");
    expect(localStorage.getItem(KEPT_KEY)).toBeNull();
    setTerminalColours({ dark: "dracula" });
    await vi.waitFor(() => expect(localStorage.getItem(KEPT_KEY)).toContain('"dracula-dark"'));
  });

  it("a family without a look of this kind has the app's default stand in", () => {
    setTerminalColours({ mode: "light", light: "dracula" });
    expect(terminalThemeId("a").id).toBe("kb-classic-light");
  });

  it("the page wears the default for a family without a light look: a dark terminal has that family's own", async () => {
    await loadLook("dracula-dark");
    page("kb-classic-light");
    document.documentElement.setAttribute("data-kbc-family", "dracula");
    expect(styleThemeId("app", "light")).toBe("kb-classic-light");
    expect(styleThemeId("app", "dark")).toBe("dracula-dark");
    document.documentElement.removeAttribute("data-kbc-family");
  });
});

describe("one terminal", () => {
  it("is drawn the other way, alone, and follows the setting again when it says the same", () => {
    setTerminalKind("a", "light");
    expect(terminalThemeId("a")).toEqual({ id: "kb-classic-light", other: true });
    expect(terminalKind("b")).toBe("dark");
    expect(stored(LOOKS_KEY)).toEqual([["a", "light"]]);
    setTerminalKind("a", "dark");
    expect(localStorage.getItem(LOOKS_KEY)).toBeNull();
    page("kb-classic-light");
    expect(terminalKind("a")).toBe("light");
  });

  it("keeps its kind through a change of the app's theme, and wears the style of that kind", () => {
    setTerminalKind("a", "light");
    setTerminalColours({ light: "flexoki" });
    page("github-dark");
    expect(terminalThemeId("a").id).toBe("flexoki-light");
  });

  it("only so many are remembered, the oldest choice goes", () => {
    for (let i = 0; i <= MAX_LOOKS; i += 1) setTerminalKind(`t${i}`, "light");
    expect(terminalKind("t0")).toBe("dark");
    expect(terminalKind("t1")).toBe("light");
    expect(stored(LOOKS_KEY)).toHaveLength(MAX_LOOKS);
  });

  it("stored entries of another shape are dropped", () => {
    localStorage.setItem(LOOKS_KEY, JSON.stringify([["a", "light"], ["b", "blue"], ["../c", "light"], "d", null, [4, "light"]]));
    expect(terminalKind("a")).toBe("light");
    for (const id of ["b", "../c", "d"]) expect(terminalKind(id)).toBe("dark");
  });
});

describe("the storage", () => {
  it("one that refuses costs only the memory of the choice", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    setTerminalColours({ mode: "light", light: "gruvbox" });
    setTerminalKind("b", "dark");
    expect(terminalThemeId("a").id).toBe("gruvbox-light");
    expect(terminalKind("b")).toBe("dark");
  });

  it("another tab's choice is taken over at once", () => {
    expect(terminalKind("a")).toBe("dark");
    localStorage.setItem(COLOURS_KEY, JSON.stringify({ mode: "light" }));
    window.dispatchEvent(new StorageEvent("storage", { key: "something-else" }));
    expect(raised).toBe(0);
    window.dispatchEvent(new StorageEvent("storage", { key: COLOURS_KEY }));
    expect(raised).toBe(1);
    expect(terminalKind("a")).toBe("light");
  });
});
