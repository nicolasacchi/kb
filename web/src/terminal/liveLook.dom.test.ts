// @vitest-environment jsdom
// When a terminal is told light or dark: a real change of the theme here, for what is on screen here, and nothing else.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const setTermLook = vi.hoisted(() => vi.fn<(id: string, look: string) => Promise<void>>());
vi.mock("../api/terms", async (load) => ({ ...(await load<typeof import("../api/terms")>()), setTermLook }));

import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { TermsApiError } from "../api/terms";
import { __resetToasts, peekToasts } from "../lib/toast";
import { BACK_MS, chooseKind, resetLiveLookForTest, resumeLook, showsTerminal, withLook } from "./liveLook";
import { LOOKS_KEY, isKindChosen, keptKind, nextKind, otherKind, resetTermStylesForTest, setTerminalColours, setTerminalKind, terminalKind } from "./termStyles";
import { beginLookRead, publishLooks, resetToldLookForTest, type Look, type LookRow } from "./toldLook";

const page = (kind: Look): void => {
  document.documentElement.setAttribute("data-kbc-theme", `kb-classic-${kind}`);
  window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
};
const list = (...rows: Array<Partial<LookRow> & { id: string }>): void =>
  publishLooks(beginLookRead(), true, rows.map((r) => ({ stale: false, ...r })));
const follower = (id: string, look: Look) => ({ id, look, look_follows: true });
const visibility = (v: "visible" | "hidden"): void => {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => v });
  document.dispatchEvent(new Event("visibilitychange"));
};
const settle = async (): Promise<void> => {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
};

beforeEach(() => {
  localStorage.clear();
  resetTermStylesForTest();
  resetToldLookForTest();
  resetLiveLookForTest();
  __resetToasts();
  setTermLook.mockReset();
  setTermLook.mockResolvedValue(undefined);
  page("dark");
});
afterEach(() => {
  resetLiveLookForTest();
  document.documentElement.removeAttribute("data-kbc-theme");
  Reflect.deleteProperty(document, "visibilityState");
  vi.useRealTimers();
});

describe("a change of the theme", () => {
  it("tells the terminals on screen that follow, once, and draws them at once", async () => {
    list(follower("a", "dark"), follower("b", "dark"), { id: "c", look: "dark" });
    showsTerminal("a");
    showsTerminal("c");
    page("light");
    expect(setTermLook.mock.calls).toEqual([["a", "light"]]);
    expect(terminalKind("a")).toBe("light");
    // Not on screen, and one that cannot: both stay as their programs are.
    expect(terminalKind("b")).toBe("dark");
    expect(terminalKind("c")).toBe("dark");
    // The theme is applied again without a change of its kind (a style, a density).
    page("light");
    await settle();
    page("light");
    expect(setTermLook).toHaveBeenCalledTimes(1);
  });

  it("opening a terminal of the other kind, and a word from another device, tell nothing", async () => {
    list(follower("a", "light"));
    const hide = showsTerminal("a");
    expect(terminalKind("a")).toBe("light");
    list(follower("a", "dark"));
    list(follower("a", "light"));
    hide();
    page("light");
    page("dark");
    showsTerminal("a");
    await settle();
    expect(setTermLook).not.toHaveBeenCalled();
  });

  it("two devices in different themes: each change is sent once, and the other one only draws it", async () => {
    // This device is dark. The other one turned the terminal light: it stays light here, in this device's light style.
    list(follower("a", "dark"));
    showsTerminal("a");
    list(follower("a", "light"));
    window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
    window.dispatchEvent(new Event("focus"));
    await settle();
    expect(setTermLook).not.toHaveBeenCalled();
    expect(terminalKind("a")).toBe("light");
    // Only this device's own next change speaks again.
    page("light");
    page("dark");
    await settle();
    expect(setTermLook.mock.calls).toEqual([["a", "dark"]]);
  });

  it("a hidden tab, and one that has just come back, tell nothing", async () => {
    vi.useFakeTimers();
    list(follower("a", "dark"));
    showsTerminal("a");
    visibility("hidden");
    page("light");
    visibility("visible");
    page("dark");
    page("light");
    expect(setTermLook).not.toHaveBeenCalled();
    vi.advanceTimersByTime(BACK_MS);
    page("dark");
    page("light");
    expect(setTermLook.mock.calls).toEqual([["a", "light"]]);
  });

  it("leaves a terminal alone that was chosen for here", async () => {
    list(follower("a", "dark"));
    showsTerminal("a");
    chooseKind("a", "light");
    await settle();
    setTermLook.mockClear();
    page("light");
    page("dark");
    await settle();
    expect(setTermLook).not.toHaveBeenCalled();
    expect(terminalKind("a")).toBe("light");
  });

  it("a choice that another device overruled is over: the next change here is sent", async () => {
    list(follower("a", "dark"));
    showsTerminal("a");
    chooseKind("a", "light");
    await settle();
    expect(isKindChosen("a")).toBe(true);
    setTermLook.mockClear();
    list(follower("a", "dark"));
    expect(isKindChosen("a")).toBe(false);
    expect(localStorage.getItem(LOOKS_KEY)).toBeNull();
    page("light");
    await settle();
    expect(setTermLook.mock.calls).toEqual([["a", "light"]]);
  });

  it("two quick changes go one after the other, and the last one stays", async () => {
    const answers: Array<() => void> = [];
    setTermLook.mockImplementation(() => new Promise((done) => answers.push(done)));
    list(follower("a", "dark"));
    showsTerminal("a");
    page("light");
    page("dark");
    page("light");
    page("dark");
    expect(setTermLook.mock.calls).toEqual([["a", "light"]]);
    answers[0]();
    await settle();
    expect(setTermLook.mock.calls).toEqual([["a", "light"], ["a", "dark"]]);
    answers[1]();
    await settle();
    expect(terminalKind("a")).toBe("dark");
    expect(setTermLook).toHaveBeenCalledTimes(2);
  });
});

describe("a choice for one terminal", () => {
  it("is told to a program that follows and remembered once it is true", async () => {
    list(follower("a", "dark"));
    chooseKind("a", "light");
    expect(terminalKind("a")).toBe("light");
    expect(isKindChosen("a")).toBe(false);
    await settle();
    expect(setTermLook.mock.calls).toEqual([["a", "light"]]);
    expect(isKindChosen("a")).toBe(true);
  });

  it("goes back when the terminal could not be told, and says why", async () => {
    setTermLook.mockRejectedValue(new TermsApiError(409, null, "Conflict"));
    list(follower("a", "dark"));
    chooseKind("a", "light");
    await settle();
    expect(terminalKind("a")).toBe("dark");
    expect(localStorage.getItem(LOOKS_KEY)).toBeNull();
    expect(peekToasts().map((t) => t.kind)).toEqual(["err"]);
    expect(peekToasts()[0].msg).toContain("too old");
  });

  it("only changes the drawing for one that does not follow, and with an older runner", () => {
    list({ id: "a", look: "dark" });
    chooseKind("a", "light");
    chooseKind("unknown", "light");
    expect(terminalKind("a")).toBe("light");
    expect(terminalKind("unknown")).toBe("light");
    expect(setTermLook).not.toHaveBeenCalled();
  });
});

describe("a program that keeps its colours", () => {
  it("keeps its ground too, until the reader decides", () => {
    page("light");
    list({ id: "a" });
    expect(terminalKind("a")).toBe("dark");
    expect(keptKind("a")).toBe("dark");
    // Shown on light anyway: it goes with the setting from now on.
    setTerminalKind("a", "light");
    expect(terminalKind("a")).toBe("light");
    expect(keptKind("a")).toBeNull();
    page("dark");
    expect(terminalKind("a")).toBe("dark");
    page("light");
    expect(terminalKind("a")).toBe("light");
    // A reload knows it.
    resetTermStylesForTest();
    expect(terminalKind("a")).toBe("light");
    // Fine as it is: dark, and nothing is said.
    setTerminalKind("a", "dark");
    expect(terminalKind("a")).toBe("dark");
    expect(keptKind("a")).toBeNull();
  });

  it("one that follows is said to be of the other kind: after a change without it, and by another device", async () => {
    list(follower("a", "dark"));
    expect(otherKind("a")).toBeNull();
    // Not on screen here, as on the Settings page.
    page("light");
    expect(setTermLook).not.toHaveBeenCalled();
    expect(otherKind("a")).toBe("dark");
    expect(keptKind("a")).toBeNull();
    // On its way it is not said, and after it there is nothing to say and no choice to keep.
    chooseKind("a", "light");
    expect(otherKind("a")).toBeNull();
    await settle();
    expect(otherKind("a")).toBeNull();
    expect(isKindChosen("a")).toBe(false);
    list(follower("a", "dark"));
    expect(otherKind("a")).toBe("dark");
    // Fine as it is.
    setTerminalKind("a", "dark");
    expect(otherKind("a")).toBeNull();
  });

  it("with the switch off, Claude and omp are on their own theme: the setting draws them and nothing is claimed", () => {
    setTerminalColours({ ownTheme: true });
    page("light");
    list({ id: "a", harness: "claude", look: "light" }, { id: "b", harness: "codex", look: "light" });
    page("dark");
    expect(terminalKind("a")).toBe("dark");
    expect(keptKind("a")).toBeNull();
    // One tap for a theme of the other kind, and back.
    chooseKind("a", "light");
    expect(terminalKind("a")).toBe("light");
    chooseKind("a", "dark");
    expect(terminalKind("a")).toBe("dark");
    expect(setTermLook).not.toHaveBeenCalled();
    // Codex has no theme from kb either way, and one that follows still does.
    expect(terminalKind("b")).toBe("light");
    expect(keptKind("b")).toBe("light");
    list({ ...follower("a", "light"), harness: "claude" });
    expect(terminalKind("a")).toBe("light");
  });

  it("nothing is said where it fits, where it follows and where the runner is older", () => {
    list({ id: "a" }, follower("b", "light"));
    for (const id of ["a", "b", "not-listed"]) expect(keptKind(id)).toBeNull();
  });
});

describe("a launch and a resume", () => {
  const body = { harness: "claude", cwd: "/w" };

  it("carry what this page draws, for a runner that takes it", () => {
    expect(withLook(body)).toBe(body);
    expect(resumeLook("a")).toBeNull();
    list();
    expect(withLook(body)).toEqual({ ...body, look: "dark" });
    page("light");
    expect(withLook(body)).toEqual({ ...body, look: "light" });
    expect(resumeLook("a")).toEqual({ look: "light" });
    setTerminalKind("a", "dark");
    expect(resumeLook("a")).toEqual({ look: "dark" });
    expect(resumeLook("a", "light")).toEqual({ look: "light" });
  });

  it("started again, it takes the choice for it or the setting, never what the old one was told", () => {
    page("light");
    list({ id: "a", look: "dark" });
    expect(terminalKind("a")).toBe("dark");
    expect(nextKind("a")).toBe("light");
    expect(resumeLook("a")).toEqual({ look: "light" });
    setTerminalKind("a", "dark");
    expect(nextKind("a")).toBe("dark");
  });

  it("with the switch off, leave the tool on its own theme", () => {
    list();
    setTerminalColours({ ownTheme: true });
    resetTermStylesForTest();
    expect(withLook(body)).toEqual({ ...body, look: "dark", own_theme: true });
    expect(resumeLook("a")).toEqual({ look: "dark", own_theme: true });
    setTerminalColours({ ownTheme: undefined });
    expect(withLook(body)).toEqual({ ...body, look: "dark" });
  });
});
