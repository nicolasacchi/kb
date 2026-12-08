// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { MoreSheet, type MoreRow, type MoreSheetProps } from "./MoreSheet";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
};

let root: Root | null = null;
let host: HTMLElement | null = null;

function mount(rows: MoreRow[], extra: Partial<MoreSheetProps> = {}) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const props: MoreSheetProps = { open: true, onClose: vi.fn(), title: "More", rows, ...extra };
  act(() => root!.render(createElement(MoreSheet, props)));
  return props;
}

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  document.body.style.overflow = "";
});

const q = <T extends Element = HTMLElement>(sel: string) => document.querySelector<T>(sel)!;
const click = (el: Element) => act(() => void (el as HTMLElement).click());
const ico = createElement("svg", { "data-ico": "" });

// jsdom replaces the global URL with one fs rejects, so build a plain path from the module's file: URL string.
const cssPath = (rel: string): string => decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, "")) + rel.slice(2);

describe("MoreSheet", () => {
  it("is a slim, title-hidden dialog named by its title, content-sized", () => {
    mount([{ icon: ico, label: "One", onSelect: () => {} }]);
    const sheet = q("[data-kb-sheet]");
    expect(sheet.getAttribute("role")).toBe("dialog");
    expect(sheet.className).toContain("kb-sheet--slim");
    expect(sheet.style.getPropertyValue("--sheet-h")).toBe("auto");
    const h = document.getElementById(sheet.getAttribute("aria-labelledby")!)!;
    expect(h.textContent).toBe("More");
    expect(h.className).toContain("kb-sheet__title--sr");
  });

  it("an action row fires onSelect once, closes the sheet, and carries icon, caption, pressed and testid", () => {
    const onSelect = vi.fn();
    const p = mount([{ icon: ico, label: "Pin", caption: "Keeps it on top", pressed: true, testId: "row-pin", onSelect }]);
    const b = q("[data-testid=row-pin]");
    expect(b.getAttribute("aria-pressed")).toBe("true");
    expect(b.querySelector("[data-ico]")).not.toBeNull();
    expect(b.textContent).toContain("Keeps it on top");
    click(b);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
  });

  it("keepOpen leaves the sheet open", () => {
    const p = mount([{ label: "Stay", keepOpen: true, testId: "s", onSelect: () => {} }]);
    click(q("[data-testid=s]"));
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("danger and disabled rows: warn class, and a disabled row never fires", () => {
    const onSelect = vi.fn();
    mount([
      { label: "Delete", danger: true, testId: "del", onSelect },
      { label: "Locked", disabled: true, testId: "lock", onSelect },
    ]);
    expect(q("[data-testid=del]").className).toContain("kb-more__row--danger");
    const locked = q<HTMLButtonElement>("[data-testid=lock]");
    expect(locked.disabled).toBe(true);
    click(locked);
    expect(onSelect).not.toHaveBeenCalled();
  });

  it("an href row is drawn through renderLink; without one it is a plain anchor", () => {
    const renderLink = vi.fn((href: string, children: ReactNode, className: string) =>
      createElement("a", { href, className, "data-routed": "" }, children),
    );
    mount([{ label: "Docs", href: "/docs" }], { renderLink });
    expect(renderLink).toHaveBeenCalledWith("/docs", expect.anything(), "kb-more__row", expect.any(Function));
    expect(q("[data-routed]").getAttribute("href")).toBe("/docs");
    act(() => root!.unmount());
    host!.remove();
    mount([{ label: "Docs", href: "/docs" }]);
    const a = q("a.kb-more__row");
    expect(a.getAttribute("href")).toBe("/docs");
    expect(a.hasAttribute("data-routed")).toBe(false);
  });

  it("a switch row is role=switch, flips once per tap and keeps the sheet open", () => {
    const onToggle = vi.fn();
    const p = mount([{ kind: "switch", label: "Wrap", checked: false, testId: "sw", onToggle }]);
    const sw = q("[data-testid=sw]");
    expect(sw.getAttribute("role")).toBe("switch");
    expect(sw.getAttribute("aria-checked")).toBe("false");
    click(sw);
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(onToggle).toHaveBeenCalledWith(true);
    expect(p.onClose).not.toHaveBeenCalled();
  });

  it("a stepper row has -, the value and + in 44 px (touch-min) cells, each acting once", () => {
    const onDecrease = vi.fn();
    const onIncrease = vi.fn();
    mount([{ kind: "stepper", label: "Text size", value: "15", onDecrease, onIncrease, canDecrease: false, testId: "st" }]);
    const dec = q<HTMLButtonElement>('[aria-label="Text size: decrease"]');
    const inc = q<HTMLButtonElement>('[aria-label="Text size: increase"]');
    expect(q("[data-testid=st] output").textContent).toBe("15");
    expect(dec.disabled).toBe(true);
    expect(dec.className).toContain("kb-more__cell");
    click(inc);
    expect(onIncrease).toHaveBeenCalledTimes(1);
    expect(onDecrease).not.toHaveBeenCalled();
  });

  it("a segment row has pressed cells, and a tap selects that value once", () => {
    const onSelect = vi.fn();
    mount([
      {
        kind: "segment",
        label: "Show",
        value: "open",
        options: [
          { value: "open", label: "Open" },
          { value: "resolved", label: "Resolved" },
          { value: "all", label: "All" },
        ],
        onSelect,
        testId: "seg",
      },
    ]);
    const cells = [...document.querySelectorAll<HTMLButtonElement>("[data-testid=seg] button")];
    expect(cells.map((c) => c.getAttribute("aria-pressed"))).toEqual(["true", "false", "false"]);
    click(cells[2]);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onSelect).toHaveBeenCalledWith("all");
  });

  it("heading and custom rows render, and attrs reach the control", () => {
    mount([
      { kind: "heading", label: "View" },
      { kind: "custom", id: "c", node: createElement("input", { id: "own" }) },
      { label: "Go", attrs: { "data-kb-viewbar-control": "go" }, onSelect: () => {} },
    ]);
    expect(q(".kb-more__heading").textContent).toBe("View");
    expect(document.getElementById("own")).not.toBeNull();
    expect(q("[data-kb-viewbar-control=go]").textContent).toBe("Go");
  });

  it("passes initialFocus and ignoreEscape through to Sheet", () => {
    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    const ignoreEscape = vi.fn(() => true);
    const p = mount([{ label: "x", onSelect: () => {} }], { initialFocus: "none", ignoreEscape });
    expect(document.activeElement).toBe(input);
    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    act(() => {
      q("[data-kb-sheet]").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(ignoreEscape).toHaveBeenCalled();
    expect(p.onClose).not.toHaveBeenCalled();
    input.remove();
  });

  it("an href row closes the sheet when followed, for the default anchor and for renderLink's onNavigate", () => {
    const onSelect = vi.fn();
    const p = mount([{ label: "Go", href: "#x", onSelect, testId: "lnk" }]);
    const a = q<HTMLAnchorElement>("a.kb-more__row");
    a.addEventListener("click", (e) => e.preventDefault());
    click(a);
    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(p.onClose).toHaveBeenCalledTimes(1);
    act(() => root!.unmount());
    host!.remove();
    const p2 = mount([{ label: "Go2", href: "/y" }], {
      renderLink: (href, children, className, onNavigate) =>
        createElement("button", { type: "button", "data-href": href, className, onClick: onNavigate }, children),
    });
    click(q("[data-href='/y']"));
    expect(p2.onClose).toHaveBeenCalledTimes(1);
  });

  it("Escape closes exactly once when ignoreEscape is absent, and when it returns false", () => {
    const p = mount([{ label: "x", onSelect: () => {} }]);
    act(() => {
      q("[data-kb-sheet]").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(p.onClose).toHaveBeenCalledTimes(1);
    act(() => root!.unmount());
    host!.remove();
    const ignoreEscape = vi.fn(() => false);
    const p2 = mount([{ label: "x", onSelect: () => {} }], { ignoreEscape });
    act(() => {
      q("[data-kb-sheet]").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(ignoreEscape).toHaveBeenCalled();
    expect(p2.onClose).toHaveBeenCalledTimes(1);
  });

  it("renders nothing when closed", () => {
    mount([{ label: "x" }], { open: false });
    expect(document.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("CSS: rows are 48 px high, cells use --touch-min, and no font size is a literal", () => {
    const css = fs.readFileSync(cssPath("./moresheet.css"), "utf8");
    expect(css).toContain("--kb-more-row-h: 48px;");
    expect(css).toMatch(/\.kb-more__row \{[^}]*min-height: var\(--kb-more-row-h\);/);
    expect(css).toMatch(/\.kb-more__cell \{[^}]*min-width: var\(--touch-min\);[^}]*min-height: var\(--touch-min\);/);
    expect(css).not.toMatch(/font-size:\s*\d/);
  });
});
