// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Sheet, toPx, type SheetProps } from "./Sheet";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;

function mount(props: Partial<SheetProps> = {}) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const p: SheetProps = {
    open: true,
    detent: "peek",
    onDetentChange: vi.fn(),
    onClose: vi.fn(),
    title: "T",
    children: createElement("button", { id: "inner" }, "inner"),
    ...props,
  };
  act(() => root!.render(createElement(Sheet, p)));
  return p;
}

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  document.body.style.overflow = "";
});

const key = (el: Element, k: string) =>
  act(() => {
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
  });

describe("Sheet", () => {
  it("moves focus into the sheet on open", () => {
    mount();
    const sheet = document.querySelector("[data-kb-sheet]")!;
    expect(sheet.contains(document.activeElement)).toBe(true);
  });

  it("restores focus to the opener on close", () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    opener.focus();
    mount();
    act(() => root!.unmount());
    expect(document.activeElement).toBe(opener);
    root = createRoot(host!);
    opener.remove();
  });

  it("Escape inside the sheet calls onClose", () => {
    const p = mount();
    key(document.getElementById("inner")!, "Escape");
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("scrim click calls onClose", () => {
    const p = mount();
    act(() => {
      (document.querySelector("[data-kb-scrim]") as HTMLElement).click();
    });
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("CSS: the focused handle has a ring, drawn inside it (the sheet clips what goes past its edge)", () => {
    const node = globalThis as unknown as { process: { getBuiltinModule(id: "node:fs"): { readFileSync(path: string, enc: "utf8"): string } } };
    const dir = decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, ""));
    const css = node.process.getBuiltinModule("node:fs").readFileSync(`${dir}sheet.css`, "utf8");
    const ring = /\.kb-sheet__handle:focus-visible \{([^}]*)\}/.exec(css)?.[1];
    expect(ring).toMatch(/outline: 2px solid var\(--accent\);/);
    expect(ring).toMatch(/outline-offset: -2px;/);
  });

  it("ArrowUp on the handle from peek goes to full; ArrowDown from full goes to peek", () => {
    const p = mount();
    key(document.querySelector('[aria-label="Resize"]')!, "ArrowUp");
    expect(p.onDetentChange).toHaveBeenCalledWith("full");
    act(() => root!.unmount());
    host!.remove();
    const q = mount({ detent: "full" });
    key(document.querySelector('[aria-label="Resize"]')!, "ArrowDown");
    expect(q.onDetentChange).toHaveBeenCalledWith("peek");
  });

  it("ArrowDown from peek closes", () => {
    const p = mount();
    key(document.querySelector('[aria-label="Resize"]')!, "ArrowDown");
    expect(p.onClose).toHaveBeenCalledTimes(1);
    expect(p.onDetentChange).not.toHaveBeenCalled();
  });

  it("exposes dialog semantics and the detent", () => {
    mount({ detent: "full" });
    const sheet = document.querySelector("[data-kb-sheet]")!;
    expect(sheet.getAttribute("role")).toBe("dialog");
    expect(sheet.getAttribute("aria-modal")).toBe("true");
    expect(sheet.getAttribute("data-detent")).toBe("full");
    const lbl = sheet.getAttribute("aria-labelledby")!;
    expect(document.getElementById(lbl)?.textContent).toBe("T");
    expect((sheet as HTMLElement).style.getPropertyValue("--sheet-h")).toBe("92vh");
  });

  it("locks body scroll while open and restores the previous inline value on unmount", () => {
    document.body.style.overflow = "scroll";
    mount();
    expect(document.body.style.overflow).toBe("hidden");
    act(() => root!.unmount());
    expect(document.body.style.overflow).toBe("scroll");
    root = createRoot(host!);
  });

  it("asSheet=false renders no dialog, scrim or lock", () => {
    mount({ asSheet: false });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(document.querySelector("[data-kb-scrim]")).toBeNull();
    expect(document.getElementById("inner")).not.toBeNull();
    expect(document.body.style.overflow).toBe("");
  });

  it("renders nothing when closed", () => {
    mount({ open: false });
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("registers a close watcher only while open as a sheet", () => {
    const instances: { live: boolean; onclose: (() => void) | null }[] = [];
    class Fake {
      live = true;
      oncancel = null;
      onclose: (() => void) | null = null;
      constructor() {
        instances.push(this);
      }
      close() {
        this.onclose?.();
        this.live = false;
      }
      destroy() {
        this.live = false;
      }
    }
    (window as unknown as { CloseWatcher?: unknown }).CloseWatcher = Fake;
    try {
      const p = mount();
      expect(instances.filter((w) => w.live).length).toBe(1);
      (instances[0] as unknown as Fake).close();
      expect(p.onClose).toHaveBeenCalledTimes(1);
      act(() => root!.unmount());
      host!.remove();
      instances.length = 0;
      mount({ asSheet: false });
      expect(instances.length).toBe(0);
      act(() => root!.unmount());
      host!.remove();
      mount({ open: false });
      expect(instances.length).toBe(0);
    } finally {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    }
  });

  describe("ignoreEscape (T17)", () => {
    // A close watcher whose requestClose() mimics the platform: a cancelable
    // `cancel` first (the hook prevents it for an ignored Esc), then `close`.
    function installWatcher() {
      const made: { requestClose: () => void }[] = [];
      class Watcher {
        oncancel: ((e: Event) => void) | null = null;
        onclose: ((e: Event) => void) | null = null;
        constructor() {
          made.push(this);
        }
        requestClose() {
          const ev = new Event("cancel", { cancelable: true });
          this.oncancel?.(ev);
          if (ev.defaultPrevented) return;
          this.onclose?.(new Event("close"));
        }
        close() {
          this.onclose?.(new Event("close"));
        }
        destroy() {}
      }
      (window as unknown as { CloseWatcher?: unknown }).CloseWatcher = Watcher;
      return made;
    }
    const uninstall = () => {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    };
    const esc = (el: Element) => {
      const ev = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
      act(() => {
        el.dispatchEvent(ev);
      });
      return ev;
    };

    it("an ignored Escape neither closes through the React handler nor the platform close request", () => {
      const made = installWatcher();
      try {
        const ignoreEscape = vi.fn((e: KeyboardEvent) => e.target instanceof Element && e.target.id === "inner");
        const p = mount({ ignoreEscape });
        const ev = esc(document.getElementById("inner")!);
        expect(ignoreEscape).toHaveBeenCalled();
        expect(ev.defaultPrevented).toBe(false);
        // The platform raises the close request in the keydown's own task.
        act(() => made[made.length - 1].requestClose());
        expect(p.onClose).not.toHaveBeenCalled();
      } finally {
        uninstall();
      }
    });

    it("without the prop Escape still closes", () => {
      const p = mount();
      const ev = esc(document.getElementById("inner")!);
      expect(ev.defaultPrevented).toBe(true);
      expect(p.onClose).toHaveBeenCalledTimes(1);
    });

    it("with the prop and a non-matching target Escape still closes", () => {
      const p = mount({ ignoreEscape: () => false });
      esc(document.getElementById("inner")!);
      expect(p.onClose).toHaveBeenCalledTimes(1);
    });
  });

  it("renders to string under the importing React major", () => {
    const html = renderToString(
      createElement(Sheet, {
        open: true,
        detent: "peek",
        onDetentChange: () => {},
        onClose: () => {},
        title: "S",
        children: "x",
      }),
    );
    expect(html).toContain("data-kb-sheet");
  });

  it("titleHidden keeps the title as the accessible name but marks it name-only", () => {
    mount({ title: "Named", titleHidden: true });
    const sheet = document.querySelector("[data-kb-sheet]")!;
    const h = sheet.querySelector("h2")!;
    expect(h.className).toContain("kb-sheet__title--sr");
    expect(sheet.getAttribute("aria-labelledby")).toBe(h.id);
    expect(h.textContent).toBe("Named");
  });

  it("an untouched title is still painted (no --sr class)", () => {
    mount();
    expect(document.querySelector("[data-kb-sheet] h2")!.className).not.toContain("--sr");
  });
});

// PHUI0: the default Sheet markup is frozen. The generated id is normalised
// because useId differs between React majors.
// Boolean data attributes serialise as "" or "true" depending on the React major.
const norm = (html: string) =>
  html.replace(/kb-sheet-title-[^"]*/g, "kb-sheet-title-ID").replace(/(data-kb-\w+)="true"/g, '$1=""');
const baseProps = {
  open: true,
  detent: "peek" as const,
  onDetentChange: () => {},
  onClose: () => {},
  title: "S",
  children: "x",
};

describe("Sheet default markup is frozen (PHUI0)", () => {
  it("matches today's markup exactly", () => {
    expect(norm(renderToString(createElement(Sheet, baseProps)))).toBe(
      '<div data-kb-scrim="" class="kb-sheet-scrim"></div>' +
        '<div role="dialog" aria-modal="true" aria-labelledby="kb-sheet-title-ID" data-kb-sheet="" data-detent="peek" class="kb-sheet" tabindex="-1" style="--sheet-h:40vh">' +
        '<button type="button" class="kb-sheet__handle" aria-label="Resize"></button>' +
        '<h2 id="kb-sheet-title-ID" class="kb-sheet__title">S</h2>' +
        '<div class="kb-sheet__body">x</div></div>',
    );
  });

  it("slim absent equals slim={false} and carries no slim class", () => {
    const a = renderToString(createElement(Sheet, baseProps));
    const b = renderToString(createElement(Sheet, { ...baseProps, slim: false }));
    expect(b).toBe(a);
    expect(a).not.toContain("kb-sheet--slim");
  });

  it("slim adds only the modifier class", () => {
    const a = norm(renderToString(createElement(Sheet, baseProps)));
    const b = norm(renderToString(createElement(Sheet, { ...baseProps, slim: true })));
    expect(b).toContain('class="kb-sheet kb-sheet--slim"');
    expect(b.replace(" kb-sheet--slim", "")).toBe(a);
  });
});

describe("Sheet non-sheet and closed markup is frozen (PH2-0A)", () => {
  it("asSheet=false renders a plain wrapper div around the children, open or closed", () => {
    for (const open of [true, false]) {
      expect(renderToString(createElement(Sheet, { ...baseProps, asSheet: false, open }))).toBe("<div>x</div>");
    }
  });

  it("a closed sheet renders nothing", () => {
    expect(renderToString(createElement(Sheet, { ...baseProps, open: false }))).toBe("");
  });
});

describe("Sheet options (PH2-0A)", () => {
  it("the new options at their defaults leave the markup byte-identical", () => {
    const a = renderToString(createElement(Sheet, baseProps));
    const b = renderToString(createElement(Sheet, { ...baseProps, initialFocus: "panel", noWrapper: false }));
    expect(b).toBe(a);
    expect(a).not.toContain("--sheet-max-h");
  });

  it('initialFocus "none" leaves focus on the caller\'s input and still restores it on close', () => {
    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    mount({ initialFocus: "none" });
    expect(document.activeElement).toBe(input);
    act(() => root!.unmount());
    expect(document.activeElement).toBe(input);
    root = createRoot(host!);
    input.remove();
  });

  it("initialFocus as a ref focuses that element", () => {
    const ref = { current: null as HTMLInputElement | null };
    mount({ initialFocus: ref, children: createElement("input", { id: "field", ref }) });
    expect(document.activeElement).toBe(document.getElementById("field"));
  });

  it('initialFocus "panel" (default) still focuses the panel', () => {
    mount();
    expect(document.activeElement).toBe(document.querySelector("[data-kb-sheet]"));
  });

  it("toPx reads dvh from the visual viewport, falls back to innerHeight, and leaves px and vh alone", () => {
    expect(toPx("120px")).toBe(120);
    expect(toPx("50vh")).toBe(window.innerHeight / 2);
    expect(toPx("50dvh")).toBe(window.innerHeight / 2);
    Object.defineProperty(window, "visualViewport", { value: { height: 500 }, configurable: true });
    try {
      expect(toPx("50dvh")).toBe(250);
      expect(toPx("50vh")).toBe(window.innerHeight / 2);
    } finally {
      Reflect.deleteProperty(window, "visualViewport");
    }
  });

  it("a fit peek is content-sized and capped at full; a default sheet carries no cap property", () => {
    mount({ peek: "fit", full: "80vh" });
    const sheet = document.querySelector("[data-kb-sheet]") as HTMLElement;
    expect(sheet.style.getPropertyValue("--sheet-h")).toBe("auto");
    expect(sheet.style.getPropertyValue("--sheet-max-h")).toBe("80vh");
    act(() => root!.unmount());
    host!.remove();
    mount({ detent: "full", peek: "fit" });
    const full = document.querySelector("[data-kb-sheet]") as HTMLElement;
    expect(full.style.getPropertyValue("--sheet-h")).toBe("92vh");
    expect(full.style.getPropertyValue("--sheet-max-h")).toBe("");
  });

  it("a dvh peek is written to the sheet as given", () => {
    mount({ peek: "60dvh" });
    expect((document.querySelector("[data-kb-sheet]") as HTMLElement).style.getPropertyValue("--sheet-h")).toBe("60dvh");
  });

  it("asSheet=false with noWrapper renders the children with no wrapper and keeps them mounted", () => {
    const html = (open: boolean) =>
      renderToString(createElement(Sheet, { ...baseProps, asSheet: false, noWrapper: true, open }));
    expect(html(true)).toBe("x");
    expect(html(false)).toBe("x");
    mount({ asSheet: false, noWrapper: true });
    const inner = document.getElementById("inner");
    expect(inner).not.toBeNull();
    expect(inner!.parentElement).toBe(host);
    act(() => root!.render(createElement(Sheet, {
      open: false, detent: "peek", onDetentChange: () => {}, onClose: () => {}, title: "T", asSheet: false, noWrapper: true,
      children: createElement("button", { id: "inner" }, "inner"),
    })));
    expect(document.getElementById("inner")).toBe(inner);
  });
});
