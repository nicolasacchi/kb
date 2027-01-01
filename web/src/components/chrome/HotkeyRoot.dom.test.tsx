// @vitest-environment jsdom
//
// "Single-key shortcuts" against the real dispatchers: the global table, a
// sequence, the terminal switch keys, a reader key and the list cursor.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, useLocation } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useReadingKey } from "../../hooks/useReadingPane";
import { useRovingCursor } from "../../hooks/useRovingCursor";
import { resetSingleKeysForTest, setSingleKeys } from "../../lib/singleKeys";
import { fixtureTerms, ordered } from "../../terminal/hub/switchTestKit";
import { useSwitchKeys } from "../../terminal/hub/useSwitchKeys";
import { setJumpChord } from "../../terminal/switcher/jumpChord";
import { setSideArrows } from "../../terminal/switcher/sideArrows";
import HotkeyRoot from "./HotkeyRoot";

vi.mock("../../hooks/useArtifactHost", () => ({ useArtifactHostSuffix: () => ".artifacts.test" }));

const ROWS = ordered(fixtureTerms()); // live order from b: a b e c
const toggleReading = vi.fn();
const activate = vi.fn();
const widgetKey = vi.fn();

function Surfaces() {
  useSwitchKeys(ROWS, "b");
  useReadingKey(true, toggleReading);
  const { focusedIndex } = useRovingCursor({ rows: 3, onActivate: activate });
  const loc = useLocation();
  return (
    <>
      <div data-testid="where">{`${loc.pathname}${loc.hash}`}</div>
      <div data-testid="cursor">{focusedIndex}</div>
      <ul role="listbox" aria-label="widget" tabIndex={0} onKeyDown={(e) => widgetKey(e.key)} />
      <input aria-label="field" />
    </>
  );
}

function mount(at = "/start") {
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={[at]}>
        <Surfaces />
        <HotkeyRoot />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const press = (key: string, init: KeyboardEventInit = {}, target: Element = document.body) =>
  fireEvent.keyDown(target, { key, ...init });
const text = (id: string) => screen.getByTestId(id).textContent;
const sheet = () => screen.queryByRole("dialog", { name: "keyboard shortcuts" });
const toggleSheet = () => act(() => void window.dispatchEvent(new CustomEvent("kb:keyhelp.toggle")));
const turn = (on: boolean) => act(() => setSingleKeys(on));

beforeEach(() => {
  window.localStorage.clear();
  resetSingleKeysForTest();
});
afterEach(() => {
  cleanup();
  window.history.replaceState(null, "", "/");
});

describe("single-key shortcuts", () => {
  const FAMILIES: [string, string[], () => boolean][] = [
    ["a global key", ["?"], () => sheet() !== null],
    ["a sequence", ["g", "m"], () => text("where") === "/memory"],
    ["a terminal switch key", ["]"], () => text("where") === "/terminals/e"],
    ["a reader key", ["r"], () => toggleReading.mock.calls.length === 1],
    ["the list cursor", ["j"], () => text("cursor") === "0"],
  ];

  it.each(FAMILIES)("%s acts by default, not while off, and again once on", (_name, keys, acted) => {
    mount();
    turn(false);
    for (const k of keys) press(k);
    expect(acted()).toBe(false);
    turn(true);
    for (const k of keys) press(k);
    expect(acted()).toBe(true);
  });

  it("off: arrows, Enter and Escape still drive the list", () => {
    mount();
    turn(false);
    // The first press lands on the first row.
    press("ArrowDown");
    expect(text("cursor")).toBe("0");
    press("ArrowDown");
    expect(text("cursor")).toBe("1");
    press("Enter");
    expect(activate).toHaveBeenCalledWith(1);
    press("Escape");
    expect(text("cursor")).toBe("-1");
  });

  it("off: a focused widget still gets its characters, and a field its typing", () => {
    mount();
    turn(false);
    press("n", {}, screen.getByRole("listbox"));
    expect(widgetKey).toHaveBeenCalledWith("n");
    // fireEvent returns false when a handler prevented the default.
    expect(press("n", {}, screen.getByLabelText("field"))).toBe(true);
  });
});

describe("the shortcuts sheet", () => {
  it("names the key of the list of terminals that is set, and none while it is off", () => {
    const keyOf = (): string | null | undefined =>
      sheet()!.querySelector('[data-kbc-cmd="terminals.jump"] kbd')?.textContent;
    const sizeKey = (): string | null | undefined =>
      sheet()!.querySelector('[data-kbc-cmd="terminals.columnSize"] kbd')?.textContent;
    mount();
    toggleSheet();
    expect(keyOf()).toBe("Alt+J");
    expect(sizeKey()).toBe("Alt+Shift+J");
    act(() => void setJumpChord("alt+/"));
    expect([keyOf(), sizeKey()]).toEqual(["Alt+/", "Alt+Shift+/"]);
    // Alt+Shift+P is a key of omp's: the left column has none then.
    act(() => void setJumpChord("alt+p"));
    expect([keyOf(), sizeKey()]).toEqual(["Alt+P", undefined]);
    act(() => void setJumpChord("off"));
    expect(sizeKey()).toBeUndefined();
    expect(sheet()!.querySelector('[data-kbc-cmd="terminals.jump"]')).toBeNull();
    act(() => void setJumpChord("alt+j"));
  });

  it("has Alt+Right, Alt+Left and what a program takes for a word instead, and none of them while they are off", () => {
    const keys = (): (string | null | undefined)[] =>
      ["sideNeeds", "sideBack", "sideWord"].map((id) => sheet()!.querySelector(`[data-kbc-cmd="terminals.${id}"] kbd`)?.textContent);
    mount();
    toggleSheet();
    expect(keys()).toEqual(["Alt+Right", "Alt+Left", "Alt+B / Alt+F"]);
    act(() => setSideArrows(false));
    expect(keys()).toEqual([undefined, undefined, undefined]);
    act(() => setSideArrows(true));
    expect(keys()[0]).toBe("Alt+Right");
  });

  it("takes the keyboard when it opens, so the arrows scroll it", () => {
    mount();
    toggleSheet();
    expect(document.activeElement).toBe(sheet());
  });

  const OFF = "Single-key shortcuts are off in this browser";

  it("does not mention the preference while it is on", () => {
    mount();
    toggleSheet();
    expect(sheet()!.textContent).not.toMatch(/single-key/i);
    expect(sheet()!.textContent).toContain("Chord prefix");
  });

  it("off: opens from its button, says so, and leads to the setting", () => {
    mount();
    turn(false);
    toggleSheet();
    expect(sheet()!.textContent).toContain(OFF);
    expect(sheet()!.textContent).not.toContain("Chord prefix");
    fireEvent.click(within(sheet()!).getByRole("link", { name: "Settings > Preferences" }));
    expect(sheet()).toBeNull();
    expect(text("where")).toBe("/settings#preferences");
  });

  it("off, on the settings page: the link changes the browser's hash, which is what the tabs follow", async () => {
    window.history.replaceState(null, "", "/settings#slo");
    mount("/settings#slo");
    turn(false);
    toggleSheet();
    fireEvent.click(within(sheet()!).getByRole("link", { name: "Settings > Preferences" }));
    await waitFor(() => expect(window.location.hash).toBe("#preferences"));
  });
});
