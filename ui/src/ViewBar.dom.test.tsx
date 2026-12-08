// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import type { Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ViewBar } from "./ViewBar";
import type { Cluster } from "./ViewBar";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = null;
  host = null;
});

function mount(clusters: Cluster[], maxVisible = 9) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(<ViewBar clusters={clusters} maxVisible={maxVisible} />));
  return host;
}

describe("ViewBar (jsdom)", () => {
  it("calls onSelect when a control is clicked", () => {
    const onSelect = vi.fn();
    const el = mount([{ label: "A", controls: [{ id: "go", label: "Go", kind: "button", onSelect }] }]);
    act(() => el.querySelector<HTMLButtonElement>("[data-kb-viewbar-control=go]")!.click());
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("passes the value on a select change", () => {
    const onSelect = vi.fn();
    const el = mount([
      {
        label: "A",
        controls: [
          {
            id: "sort",
            label: "Sort",
            kind: "select",
            value: "a",
            options: [
              { value: "a", label: "A" },
              { value: "b", label: "B" },
            ],
            onSelect,
          },
        ],
      },
    ]);
    const sel = el.querySelector<HTMLSelectElement>("select")!;
    act(() => {
      const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!;
      setter.call(sel, "b");
      sel.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(onSelect).toHaveBeenCalledWith("b");
  });

  it("lists overflow in the popover, closes on Escape, and overflow items stay operable", () => {
    const spies = [vi.fn(), vi.fn(), vi.fn()];
    const controls = ["c1", "c2", "c3", "c4", "c5", "c6"].map((id, i) => ({
      id,
      label: `L-${id}`,
      kind: "button" as const,
      key: i >= 3 ? `k${i}` : undefined,
      onSelect: spies[i - 3],
    }));
    const el = mount([{ label: "A", controls }], 3);
    const more = el.querySelector<HTMLButtonElement>("[data-kb-viewbar-more]")!;
    expect(el.querySelector("[role=menu]")).toBeNull();
    act(() => more.click());
    expect(more.getAttribute("aria-expanded")).toBe("true");
    expect(el.querySelectorAll("[role=menu] [role=menuitem]").length).toBe(3);
    expect(el.querySelector("[role=menu]")!.textContent).toContain("k3");
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(el.querySelector("[role=menu]")).toBeNull();
    act(() => more.click());
    act(() => el.querySelectorAll<HTMLButtonElement>("[role=menu] [role=menuitem]")[1].click());
    expect(spies[1]).toHaveBeenCalledTimes(1);
    expect(el.querySelector("[role=menu]")).toBeNull();
  });

  it("closes the popover on an outside pointerdown", () => {
    const controls = ["c1", "c2", "c3"].map((id) => ({ id, label: id, kind: "button" as const }));
    const el = mount([{ label: "A", controls }], 1);
    act(() => el.querySelector<HTMLButtonElement>("[data-kb-viewbar-more]")!.click());
    expect(el.querySelector("[role=menu]")).not.toBeNull();
    act(() => {
      document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
    expect(el.querySelector("[role=menu]")).toBeNull();
  });
});

// PH2-0A: the default desktop bar markup is frozen. Boolean data attributes serialise as "" or "true" by React major.
const normData = (html: string) => html.replace(/(data-kb-[\w-]+)="true"/g, '$1=""');

describe("ViewBar default markup is frozen (PH2-0A)", () => {
  it("matches today's desktop markup exactly", () => {
    const clusters: Cluster[] = [
      {
        label: "Sort",
        controls: [
          {
            id: "sort",
            label: "Sort",
            kind: "select",
            value: "a",
            options: [
              { value: "a", label: "A" },
              { value: "b", label: "B" },
            ],
          },
          {
            id: "dir",
            label: "Dir",
            kind: "segment",
            value: "asc",
            options: [
              { value: "asc", label: "Asc" },
              { value: "desc", label: "Desc" },
            ],
          },
        ],
      },
      {
        label: "View",
        controls: [
          { id: "dense", label: "Dense", kind: "toggle", active: true },
          { id: "go", label: "Go", kind: "button", icon: <i>+</i> },
          { id: "extra", label: "Extra", kind: "button" },
        ],
      },
    ];
    const html = renderToString(<ViewBar title="Library" count={3} maxVisible={4} clusters={clusters} />);
    expect(normData(html)).toBe(
      '<div data-kb-viewbar="" role="toolbar" aria-label="Library" class="kb-viewbar">' +
        '<div class="kb-viewbar__lead"><span class="kb-viewbar__title">Library</span><span class="kb-viewbar__count">3</span></div>' +
        '<div class="kb-viewbar__clusters">' +
        '<fieldset data-kb-viewbar-cluster="" class="kb-viewbar__cluster"><legend class="kb-viewbar__legend">Sort</legend>' +
        '<span><span class="kb-viewbar__item"><label class="kb-viewbar__field"><span class="kb-viewbar__field-label">Sort</span>' +
        '<select class="kb-viewbar__select" data-kb-viewbar-control="sort" title="Sort"><option value="a" selected="">A</option><option value="b">B</option></select></label></span></span>' +
        '<span><span class="kb-viewbar__item"><div role="group" aria-label="Dir" class="kb-viewbar__segment" data-kb-viewbar-control="dir" title="Dir">' +
        '<button type="button" class="kb-viewbar__btn" aria-pressed="true">Asc</button><button type="button" class="kb-viewbar__btn" aria-pressed="false">Desc</button></div></span></span>' +
        "</fieldset>" +
        '<fieldset data-kb-viewbar-cluster="" class="kb-viewbar__cluster"><legend class="kb-viewbar__legend">View</legend>' +
        '<span><span class="kb-viewbar__item"><button type="button" class="kb-viewbar__btn" data-kb-viewbar-control="dense" aria-pressed="true" title="Dense"><span>Dense</span></button></span></span>' +
        '<span><span class="kb-viewbar__item"><button type="button" class="kb-viewbar__btn" data-kb-viewbar-control="go" title="Go"><i>+</i><span>Go</span></button></span></span>' +
        "</fieldset>" +
        '<span class="kb-viewbar__more"><button type="button" class="kb-viewbar__btn" data-kb-viewbar-more="" aria-haspopup="menu" aria-expanded="false">More</button></span>' +
        "</div></div>",
    );
  });
});
