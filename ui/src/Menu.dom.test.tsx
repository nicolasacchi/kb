// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Menu, type MenuItem } from "./Menu";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
});

function mount(node: ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}

const key = (el: Element, k: string) =>
  act(() => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
  });

function items(onSelect = vi.fn()): MenuItem[] {
  return [
    { heading: "Verbs" },
    { id: "a", label: "Alpha", onSelect },
    { id: "b", label: "Beta", onSelect: vi.fn(), disabled: true, reason: "Not now" },
    { rule: true },
    { id: "c", label: "Gamma", keys: "g", onSelect: vi.fn(), tone: "danger" },
    { id: "d", label: "Delta", onSelect: vi.fn() },
  ];
}

for (const variant of ["menu", "listbox"] as const) {
  describe(`Menu (${variant})`, () => {
    const itemRole = variant === "menu" ? "menuitem" : "option";
    const open = (el: HTMLElement) => act(() => el.querySelector<HTMLButtonElement>("button")!.click());
    const mounted = (extra: Partial<Parameters<typeof Menu>[0]> = {}) =>
      mount(<Menu variant={variant} trigger={{ label: "More", icon: <i /> }} items={items()} {...extra} />);

    it("opens with the right roles, skips disabled items and shows the reason", () => {
      const el = mounted();
      expect(el.querySelector('[role="menu"],[role="listbox"]')).toBeNull();
      open(el);
      const surface = el.querySelector(`[role="${variant}"]`)!;
      expect(surface).not.toBeNull();
      expect(surface.querySelectorAll(`[role="${itemRole}"]`).length).toBe(4);
      expect(surface.textContent).toContain("Not now");
      expect(el.querySelector("button")!.getAttribute("aria-expanded")).toBe("true");
      // focus lands on the first enabled item
      expect(document.activeElement?.textContent).toBe("Alpha");
    });

    it("arrows, Home and End move focus and wrap, skipping the disabled item", () => {
      const el = mounted();
      open(el);
      const surface = el.querySelector(`[role="${variant}"]`)!;
      key(document.activeElement!, "ArrowDown");
      expect(document.activeElement?.textContent).toBe("Gamma");
      key(document.activeElement!, "End");
      expect(document.activeElement?.textContent).toBe("Delta");
      key(document.activeElement!, "ArrowDown");
      expect(document.activeElement?.textContent).toBe("Alpha");
      key(document.activeElement!, "ArrowUp");
      expect(document.activeElement?.textContent).toBe("Delta");
      key(document.activeElement!, "Home");
      expect(document.activeElement?.textContent).toBe("Alpha");
      expect(surface.isConnected).toBe(true);
    });

    it("Escape closes and returns focus to the trigger", () => {
      const el = mounted();
      open(el);
      key(document.activeElement!, "Escape");
      expect(el.querySelector(`[role="${variant}"]`)).toBeNull();
      expect(document.activeElement).toBe(el.querySelector("button"));
    });

    it("selecting an item runs it, closes and returns focus to the trigger", () => {
      const onSelect = vi.fn();
      const el = mounted({ items: items(onSelect) });
      open(el);
      act(() => (document.activeElement as HTMLElement).click());
      expect(onSelect).toHaveBeenCalledTimes(1);
      expect(el.querySelector(`[role="${variant}"]`)).toBeNull();
      expect(document.activeElement).toBe(el.querySelector("button"));
    });

    it("an outside pointerdown closes it, an inside one does not", () => {
      const el = mounted();
      open(el);
      act(() => void el.querySelector(`[role="${variant}"]`)!.dispatchEvent(new Event("pointerdown", { bubbles: true })));
      expect(el.querySelector(`[role="${variant}"]`)).not.toBeNull();
      act(() => void document.body.dispatchEvent(new Event("pointerdown", { bubbles: true })));
      expect(el.querySelector(`[role="${variant}"]`)).toBeNull();
    });

    it("consumes Escape, arrows, Home, End and Enter on an item, but a bare letter propagates", () => {
      const el = mounted();
      const seen: string[] = [];
      const spy = (e: Event) => seen.push((e as KeyboardEvent).key);
      document.addEventListener("keydown", spy);
      try {
        open(el);
        for (const k of ["ArrowDown", "ArrowUp", "Home", "End", "Enter", " "]) key(document.activeElement!, k);
        expect(seen).toEqual([]);
        key(document.activeElement!, "a");
        key(document.activeElement!, "g");
        expect(seen).toEqual(["a", "g"]);
        key(document.activeElement!, "Escape");
        expect(seen).toEqual(["a", "g"]);
      } finally {
        document.removeEventListener("keydown", spy);
      }
    });

    it("a closed menu stops nothing, even Escape and arrows on the trigger", () => {
      const el = mounted();
      const seen: string[] = [];
      const spy = (e: Event) => seen.push((e as KeyboardEvent).key);
      document.addEventListener("keydown", spy);
      try {
        for (const k of ["Escape", "ArrowDown", "Enter", "a"]) key(el.querySelector("button")!, k);
        expect(seen).toEqual(["Escape", "ArrowDown", "Enter", "a"]);
      } finally {
        document.removeEventListener("keydown", spy);
      }
    });

    it("type-ahead is off by default and moves focus only when opted in", () => {
      const off = mounted();
      open(off);
      key(document.activeElement!, "d");
      expect(document.activeElement?.textContent).toBe("Alpha");
      act(() => root!.unmount());
      off.remove();
      const on = mounted({ typeahead: true });
      open(on);
      key(document.activeElement!, "d");
      expect(document.activeElement?.textContent).toBe("Delta");
    });
  });
}

describe("Menu trigger and surface options", () => {
  it("a render-prop trigger gets the open state, a ref and aria props", () => {
    const el = mount(
      <Menu
        items={items()}
        trigger={({ open, toggle, ref, aria }) => (
          <button ref={ref} type="button" data-open={String(open)} onClick={toggle} {...aria}>
            T
          </button>
        )}
      />,
    );
    const t = el.querySelector("button")!;
    expect(t.getAttribute("aria-haspopup")).toBe("menu");
    act(() => t.click());
    expect(t.getAttribute("data-open")).toBe("true");
    expect(t.getAttribute("aria-controls")).toBe(el.querySelector('[role="menu"]')!.id);
    key(document.activeElement!, "Escape");
    expect(document.activeElement).toBe(t);
  });

  it("className lands on the surface and fixed adds the fixed modifier", () => {
    const el = mount(<Menu items={items()} className="kb-popover" fixed trigger={{ label: "More", icon: <i /> }} />);
    act(() => el.querySelector("button")!.click());
    const surface = el.querySelector('[role="menu"]')!;
    expect(surface.classList.contains("kb-popover")).toBe(true);
    expect(surface.classList.contains("kb-menu__surface--fixed")).toBe(true);
  });
});
