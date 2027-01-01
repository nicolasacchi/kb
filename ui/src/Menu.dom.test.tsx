// @vitest-environment jsdom
import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Menu, menuMaxHeight, type MenuItem } from "./Menu";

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

const cur = () => document.activeElement?.querySelector(".kb-menu__label")?.textContent;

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
      expect(cur()).toBe("Alpha");
    });

    it("arrows, Home and End move focus and wrap, skipping the disabled item", () => {
      const el = mounted();
      open(el);
      const surface = el.querySelector(`[role="${variant}"]`)!;
      key(document.activeElement!, "ArrowDown");
      expect(cur()).toBe("Gamma");
      key(document.activeElement!, "End");
      expect(cur()).toBe("Delta");
      key(document.activeElement!, "ArrowDown");
      expect(cur()).toBe("Alpha");
      key(document.activeElement!, "ArrowUp");
      expect(cur()).toBe("Delta");
      key(document.activeElement!, "Home");
      expect(cur()).toBe("Alpha");
      expect(surface.isConnected).toBe(true);
    });

    it("an item with an address is a link: a plain click and the keyboard choose it, a click with a modifier is the browser's", () => {
      vi.useFakeTimers();
      try {
        const onSelect = vi.fn();
        const el = mounted({ items: [{ id: "a", label: "Alpha", href: "/alpha", onSelect, hint: "2 wait" }] });
        open(el);
        const link = (): HTMLAnchorElement => el.querySelector<HTMLAnchorElement>("[data-kb-menu-item]")!;
        expect([link().tagName, link().getAttribute("href"), link().getAttribute("role")]).toEqual(["A", "/alpha", itemRole]);
        expect(document.activeElement).toBe(link());
        let taken: boolean | null = null;
        // After the Menu has seen it. jsdom follows no link: what counts is whether the browser would.
        el.addEventListener("click", (e) => {
          taken = e.defaultPrevented;
          e.preventDefault();
        });
        const click = (init: MouseEventInit): void => act(() => void link().dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true, ...init })));
        click({ shiftKey: true });
        expect(taken).toBe(false);
        expect(onSelect).not.toHaveBeenCalled();
        act(() => vi.runAllTimers());
        expect(el.querySelector("[data-kb-menu-item]")).toBeNull();
        open(el);
        click({});
        expect(taken).toBe(true);
        expect(onSelect).toHaveBeenCalledTimes(1);
        open(el);
        key(document.activeElement!, " ");
        expect(onSelect).toHaveBeenCalledTimes(2);
        expect(el.querySelector("[data-kb-menu-item]")).toBeNull();
      } finally {
        vi.useRealTimers();
      }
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
      expect(cur()).toBe("Alpha");
      act(() => root!.unmount());
      off.remove();
      const on = mounted({ typeahead: true });
      open(on);
      key(document.activeElement!, "d");
      expect(cur()).toBe("Delta");
    });
  });
}

describe("Menu height", () => {
  it("a surface that fits is left alone, a taller one ends before the edge of the window", () => {
    expect(menuMaxHeight(40, 600, 720)).toBeUndefined();
    expect(menuMaxHeight(40, 672, 720)).toBeUndefined();
    expect(menuMaxHeight(40, 700, 720)).toBe(672);
    expect(menuMaxHeight(700, 300, 720)).toBe(160);
  });
});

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

// DK-U0b - accessibility follow-up: a named surface, a described disabled item, focus-out closes.
describe("Menu accessibility (DK-U0b)", () => {
  const surfaceOf = (el: HTMLElement) => el.querySelector<HTMLElement>('[role="menu"],[role="listbox"]')!;
  const focusOut = (from: Element, to: Element | null) =>
    act(() => {
      from.dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: to }));
    });

  for (const variant of ["menu", "listbox"] as const) {
    it(`the ${variant} surface is named by its IconBtn trigger`, () => {
      const el = mount(<Menu variant={variant} items={items()} trigger={{ label: "More actions", icon: <i /> }} />);
      act(() => el.querySelector("button")!.click());
      const by = surfaceOf(el).getAttribute("aria-labelledby")!;
      expect(by).toBeTruthy();
      const t = document.getElementById(by)!;
      expect(t).toBe(el.querySelector("button"));
      expect(t.getAttribute("aria-label")).toBe("More actions");
    });
  }

  it("a caller's trigger id wins over the generated one", () => {
    const el = mount(<Menu items={items()} trigger={{ label: "More", icon: <i />, id: "mine" }} />);
    act(() => el.querySelector("button")!.click());
    expect(surfaceOf(el).getAttribute("aria-labelledby")).toBe("mine");
    expect(el.querySelector("button")!.id).toBe("mine");
  });

  it("a render-prop trigger gets triggerId, and the surface points at it", () => {
    const el = mount(
      <Menu
        items={items()}
        trigger={({ toggle, ref, aria, triggerId }) => (
          <button ref={ref} id={triggerId} aria-label="Custom" type="button" onClick={toggle} {...aria}>
            T
          </button>
        )}
      />,
    );
    act(() => el.querySelector("button")!.click());
    const by = surfaceOf(el).getAttribute("aria-labelledby")!;
    expect(document.getElementById(by)!.getAttribute("aria-label")).toBe("Custom");
  });

  it("surfaceLabel names the surface with aria-label when the trigger cannot be linked", () => {
    const el = mount(
      <Menu
        items={items()}
        surfaceLabel="Page actions"
        trigger={({ toggle, ref, aria }) => (
          <button ref={ref} type="button" onClick={toggle} {...aria}>
            T
          </button>
        )}
      />,
    );
    act(() => el.querySelector("button")!.click());
    expect(surfaceOf(el).getAttribute("aria-label")).toBe("Page actions");
    expect(surfaceOf(el).hasAttribute("aria-labelledby")).toBe(false);
  });

  it("a disabled item's reason is tied to the item with aria-describedby; no reason, no attribute", () => {
    const el = mount(
      <Menu
        items={[
          ...items(),
          { id: "e", label: "Eps", onSelect: () => {}, disabled: true },
          { id: "f", label: "Zeta", onSelect: () => {}, reason: "enabled so no caption" },
        ]}
        trigger={{ label: "More", icon: <i /> }}
      />,
    );
    act(() => el.querySelector("button")!.click());
    const beta = Array.from(el.querySelectorAll<HTMLElement>("[data-kb-menu-item]")).find((b) => b.textContent === "Beta")!;
    const reason = document.getElementById(beta.getAttribute("aria-describedby")!)!;
    expect(reason.textContent).toBe("Not now");
    const byText = (t: string) => Array.from(el.querySelectorAll<HTMLElement>("[data-kb-menu-item]")).find((b) => b.textContent === t)!;
    expect(byText("Alpha").hasAttribute("aria-describedby")).toBe(false);
    expect(byText("Eps").hasAttribute("aria-describedby")).toBe(false);
    expect(byText("Zeta").hasAttribute("aria-describedby")).toBe(false);
  });

  it("focus leaving to an element outside closes it without refocusing the trigger", () => {
    const outside = document.createElement("input");
    document.body.appendChild(outside);
    try {
      const el = mount(<Menu items={items()} trigger={{ label: "More", icon: <i /> }} />);
      act(() => el.querySelector("button")!.click());
      focusOut(document.querySelector("[data-kb-menu-item]")!, outside);
      expect(surfaceOf(el)).toBeNull();
      expect(document.activeElement).not.toBe(el.querySelector("button"));
    } finally {
      outside.remove();
    }
  });

  it("focus moving within the wrapper, or to nowhere (null), keeps it open", () => {
    const el = mount(<Menu items={items()} trigger={{ label: "More", icon: <i /> }} />);
    act(() => el.querySelector("button")!.click());
    const first = document.querySelector("[data-kb-menu-item]")!;
    focusOut(first, el.querySelector("button"));
    expect(surfaceOf(el)).not.toBeNull();
    focusOut(first, el.querySelectorAll("[data-kb-menu-item]")[2]);
    expect(surfaceOf(el)).not.toBeNull();
    focusOut(first, null);
    expect(surfaceOf(el)).not.toBeNull();
  });
});

describe("Menu returnFocus=origin", () => {
  const send = (el: Element, type: string, detail = 0) =>
    act(() => void el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, detail })));
  const field = () => host!.querySelector("input")!;
  const trigger = () => host!.querySelector("button")!;
  const row = (label: string) =>
    Array.from(host!.querySelectorAll<HTMLElement>("[data-kb-menu-item]")).find((b) => b.textContent === label)!;
  const view = (extra: Partial<Parameters<typeof Menu>[0]> = {}, list: MenuItem[] = items()) =>
    mount(
      <div>
        <input />
        <Menu trigger={{ label: "More", icon: <i /> }} items={list} {...extra} />
      </div>,
    );
  // What a mouse press does: mousedown, then the browser focuses the button, then the click.
  const pressTrigger = () => {
    send(trigger(), "mousedown", 1);
    act(() => trigger().focus());
    act(() => trigger().click());
  };

  it("a row chosen by pointer gives the focus back to where it was, before onSelect", () => {
    const at: Array<Element | null> = [];
    view({ returnFocus: "origin" }, items(vi.fn(() => at.push(document.activeElement))));
    act(() => field().focus());
    pressTrigger();
    send(row("Alpha"), "click", 1);
    expect(document.activeElement).toBe(field());
    expect(at).toEqual([field()]);
  });

  it("a keyboard choice and Esc go to the trigger", () => {
    view({ returnFocus: "origin" });
    act(() => field().focus());
    pressTrigger();
    send(row("Alpha"), "click", 0);
    expect(document.activeElement).toBe(trigger());
    act(() => field().focus());
    pressTrigger();
    key(document.activeElement!, "Escape");
    expect(document.activeElement).toBe(trigger());
  });

  it("an origin that is gone gives the focus to the trigger", () => {
    view({ returnFocus: "origin" });
    act(() => field().focus());
    pressTrigger();
    field().remove();
    send(row("Alpha"), "click", 1);
    expect(document.activeElement).toBe(trigger());
  });

  it("a press on the trigger that opened nothing does not count for a later opening by key", () => {
    view({ returnFocus: "origin" });
    act(() => field().focus());
    send(trigger(), "mousedown", 1);
    act(() => trigger().focus());
    key(trigger(), "Enter");
    act(() => trigger().click());
    send(row("Alpha"), "click", 1);
    expect(document.activeElement).toBe(trigger());
  });

  it("gives the focus back without scrolling to it", () => {
    view({ returnFocus: "origin" });
    act(() => field().focus());
    pressTrigger();
    const focus = vi.spyOn(field(), "focus");
    send(row("Alpha"), "click", 1);
    expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  });

  it("without the prop a row chosen by pointer focuses the trigger", () => {
    view();
    act(() => field().focus());
    pressTrigger();
    send(row("Alpha"), "click", 1);
    expect(document.activeElement).toBe(trigger());
  });
});
