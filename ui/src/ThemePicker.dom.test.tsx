// @vitest-environment jsdom
// The family list as a list box: what a screen reader finds in it, the keys, the search and the groups.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import ThemePicker, { type ThemePickerController } from "./ThemePicker";
import { RECENT_KEY } from "./themes/recent";
import type { ThemeAppearance } from "./themes/apply";
import { KBC_THEME_FAMILIES } from "./themes/registry.gen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const byLook = (kind: "light" | "dark", has: boolean) =>
  KBC_THEME_FAMILIES.filter((f) => f.members.some((m) => m.appearance === kind) === has).map((f) => f.family);
/// The rows of a dark page on which nothing was chosen before: the first family is the current one.
const FAMILIES = [...byLook("dark", true), ...byLook("dark", false)];

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  localStorage.clear();
  vi.useRealTimers();
});

function mount(opts: { family?: string; appearance?: ThemeAppearance; floating?: boolean } = {}) {
  let family = opts.family ?? FAMILIES[0];
  let appearance: ThemeAppearance = opts.appearance ?? "dark";
  const onClose = vi.fn();
  const controller = {
    appearance: () => appearance,
    family: () => family,
    setAppearance: vi.fn((next: ThemeAppearance) => {
      appearance = next;
    }),
    setFamily: vi.fn((next: string) => {
      family = next;
    }),
    preview: vi.fn(),
    revert: vi.fn(),
  } satisfies ThemePickerController;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(<ThemePicker controller={controller} inline={!opts.floating} onClose={onClose} extras={() => <button id="after" />} />));
  const options = [...host.querySelectorAll<HTMLElement>('[role="option"]')];
  return {
    controller,
    onClose,
    options,
    list: host.querySelector<HTMLElement>('[role="listbox"]')!,
    search: host.querySelector<HTMLInputElement>("[data-kbc-theme-search]")!,
  };
}

const row = (family: string): HTMLElement => host!.querySelector<HTMLElement>(`[data-kbc-theme-family="${family}"]`)!;
const groups = (): Record<string, string[]> =>
  Object.fromEntries(
    [...host!.querySelectorAll('[role="listbox"] > [role="group"]')].map((g) => [
      g.getAttribute("aria-label")!,
      [...g.querySelectorAll<HTMLElement>("[data-kbc-theme-family]")].map((r) => r.dataset.kbcThemeFamily!),
    ]),
  );
const receipt = (): string => host!.querySelector(".kbc-themepicker__receipt")!.textContent ?? "";

function type(input: HTMLInputElement, text: string): void {
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const press = (el: HTMLElement, key: string) =>
  act(() => void el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));

describe("ThemePicker family list", () => {
  it("holds groups of options, and every family once", () => {
    const { list, options } = mount();
    expect([...list.children].every((c) => c.getAttribute("role") === "group")).toBe(true);
    for (const o of options) expect(o.parentElement!.parentElement).toBe(list);
    expect(options.map((o) => o.dataset.kbcThemeFamily)).toEqual(FAMILIES);
  });

  it("is one tab stop in a page; the arrows move the focus and preview, and do not choose", () => {
    const { controller, options } = mount();
    expect(options.filter((o) => o.tabIndex === 0)).toEqual([options[0]]);
    act(() => options[0].focus());
    press(options[0], "ArrowDown");
    expect(document.activeElement).toBe(options[1]);
    expect(options.filter((o) => o.tabIndex === 0)).toEqual([options[1]]);
    expect(controller.preview).toHaveBeenLastCalledWith(FAMILIES[1], "dark");
    expect(controller.setFamily).not.toHaveBeenCalled();
  });

  it("leaving the list with the keyboard ends the preview; a chosen family stays", () => {
    const { controller, options } = mount();
    act(() => options[1].focus());
    controller.revert.mockClear();
    act(() => document.getElementById("after")!.focus());
    expect(controller.revert).toHaveBeenCalledTimes(1);
    expect(options[0].getAttribute("aria-selected")).toBe("true");

    act(() => options[2].focus());
    act(() => options[2].click());
    act(() => document.getElementById("after")!.focus());
    expect(controller.setFamily).toHaveBeenCalledWith(FAMILIES[2]);
    expect(options[2].getAttribute("aria-selected")).toBe("true");
  });
});

describe("finding a theme among many", () => {
  it("the current one and the last chosen are on top, then the page's kind, then those with only the other look", () => {
    localStorage.setItem(RECENT_KEY, JSON.stringify(["dracula", "nord", "gone-in-this-build"]));
    mount({ family: "nord", appearance: "light" });
    const g = groups();
    expect(Object.keys(g)).toEqual(["Last used", "Light", "Dark only"]);
    expect(g["Last used"]).toEqual(["nord", "dracula"]);
    expect(g.Light).toContain("paper");
    expect(g["Dark only"]).toContain("abyss");
    expect(g["Dark only"]).not.toContain("dracula");
    expect(row("dracula").textContent).toContain("dark only");
    expect(row("nord").textContent).not.toContain("only");
  });

  it("a name narrows the groups, accents or not; a name that is no theme says so", () => {
    const { search } = mount();
    type(search, "ROSE");
    expect(Object.values(groups()).flat()).toEqual(["rose-pine", "rose-pine-main"]);
    type(search, "no such theme");
    expect(groups()).toEqual({});
    expect(host!.querySelector('[role="status"]')!.textContent).toBe("No theme with this name.");
    type(search, "");
    expect(Object.values(groups()).flat()).toHaveLength(KBC_THEME_FAMILIES.length);
  });

  it("floating: the field has the focus, Enter takes the one that is found, the arrows try the rows and Escape goes back", () => {
    const { controller, onClose, search } = mount({ floating: true });
    expect(document.activeElement).toBe(search);
    type(search, "solarized");
    press(search, "ArrowUp");
    expect(controller.preview).toHaveBeenLastCalledWith("solarized", "dark");
    expect(search.getAttribute("aria-activedescendant")).toBe(row("solarized").id);
    controller.revert.mockClear();
    press(search, "Escape");
    expect(controller.revert).toHaveBeenCalled();
    expect(controller.setFamily).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("floating: Enter chooses the first theme found, and it and the one before it are on top the next time", () => {
    const { controller, search } = mount({ family: "nord", floating: true });
    type(search, "everf");
    press(search, "Enter");
    expect(controller.setFamily).toHaveBeenCalledWith("everforest");
    expect(JSON.parse(localStorage.getItem(RECENT_KEY)!)).toEqual(["everforest", "nord"]);
  });

  it("in a page, the arrow goes from the field to the first row, and Escape there ends the preview", () => {
    const { controller, search } = mount();
    type(search, "nord");
    act(() => search.focus());
    press(search, "ArrowDown");
    expect(document.activeElement).toBe(row("nord"));
    expect(controller.preview).toHaveBeenLastCalledWith("nord", "dark");
    controller.revert.mockClear();
    press(row("nord"), "Escape");
    expect(controller.revert).toHaveBeenCalledTimes(1);
    expect(row("nord").getAttribute("aria-selected")).toBe("false");
  });

  it("the pointer has to rest on a row: crossing the list tries nothing", () => {
    vi.useFakeTimers();
    const { controller } = mount();
    const over = (el: HTMLElement) => act(() => void el.dispatchEvent(new MouseEvent("mousemove", { bubbles: true })));
    over(row("nord"));
    over(row("gruvbox"));
    act(() => void vi.advanceTimersByTime(500));
    expect(controller.preview.mock.calls).toEqual([["gruvbox", "dark"]]);
    // Over another row and back again: the page stays as the row under the pointer says.
    over(row("nord"));
    over(row("gruvbox"));
    act(() => void vi.advanceTimersByTime(500));
    expect(controller.preview).toHaveBeenCalledTimes(1);
  });
});

describe("a theme with one look", () => {
  it("is tried and chosen in the look it has, and says what the page does", () => {
    const { controller } = mount({ appearance: "light" });
    act(() => row("dracula").focus());
    expect(controller.preview).toHaveBeenLastCalledWith("dracula", "dark");
    expect(receipt()).toContain("Only a dark look. Choosing it makes the page dark.");
    act(() => row("dracula").click());
    expect(controller.setFamily).toHaveBeenCalledWith("dracula");
    expect(controller.setAppearance).toHaveBeenCalledWith("dark");
    expect(receipt()).toContain("Only a dark look. When the page is light, kb classic is shown.");
  });

  it("chosen, on a page of the other kind: the receipt says what is shown instead", () => {
    mount({ family: "dracula", appearance: "light" });
    expect(receipt()).toContain("Only a dark look. The page is light now, so kb classic is shown.");
  });

  it("a theme with both looks keeps the page's own choice", () => {
    const { controller } = mount({ appearance: "light" });
    act(() => row("nord").click());
    expect(controller.setAppearance).not.toHaveBeenCalled();
    expect(receipt()).not.toContain("Only a");
  });
});
