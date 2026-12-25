// @vitest-environment jsdom
// The family list as a list box: what a screen reader finds in it, and the keys of the picker that stands in a page.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import ThemePicker, { type ThemePickerController } from "./ThemePicker";
import { KBC_THEME_FAMILIES } from "./themes/registry.gen";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const FAMILIES = KBC_THEME_FAMILIES.map((f) => f.family);

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
});

function mount() {
  let family = FAMILIES[0];
  const controller = {
    appearance: () => "dark" as const,
    family: () => family,
    setAppearance: vi.fn(),
    setFamily: vi.fn((next: string) => {
      family = next;
    }),
    preview: vi.fn(),
    revert: vi.fn(),
  } satisfies ThemePickerController;
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(<ThemePicker controller={controller} inline extras={() => <button id="after" />} />));
  const options = [...host.querySelectorAll<HTMLElement>('[role="option"]')];
  return { controller, options, list: host.querySelector<HTMLElement>('[role="listbox"]')! };
}

const press = (el: HTMLElement, key: string) =>
  act(() => void el.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true })));

describe("ThemePicker family list", () => {
  it("holds its options directly: nothing between a list box and its options", () => {
    const { list, options } = mount();
    expect([...list.children]).toEqual(options);
    expect(options).toHaveLength(FAMILIES.length);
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
