// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import type { Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ViewBar } from "./ViewBar";
import type { Cluster, ViewBarProps } from "./ViewBar";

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

describe("ViewBar opt-ins (PH2-0A)", () => {
  function mountWith(props: Partial<ViewBarProps> & Pick<ViewBarProps, "clusters">) {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(<ViewBar {...props} />));
    return host;
  }
  const ico = <svg data-ico="" />;
  const btn = (id: string, extra: Record<string, unknown> = {}) => ({ id, label: `L-${id}`, kind: "button" as const, ...extra });
  const sel = (el: HTMLElement, id: string) => el.querySelector<HTMLElement>(`[data-kb-viewbar-control=${id}]`)!;
  const change = (s: HTMLSelectElement, v: string) =>
    act(() => {
      Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value")!.set!.call(s, v);
      s.dispatchEvent(new Event("change", { bubbles: true }));
    });

  it("iconOnly hides the label span but keeps aria-label and title, and runs the control", () => {
    const onSelect = vi.fn();
    const el = mountWith({ iconOnly: true, clusters: [{ label: "A", controls: [btn("go", { icon: ico, onSelect }), btn("txt")] }] });
    const go = sel(el, "go");
    expect(go.querySelector("span")).toBeNull();
    expect(go.getAttribute("aria-label")).toBe("L-go");
    expect(go.getAttribute("title")).toBe("L-go");
    expect(go.querySelector("[data-ico]")).not.toBeNull();
    act(() => go.click());
    expect(onSelect).toHaveBeenCalledTimes(1);
    // a control with no icon keeps its text: an icon-only bar never produces an unnamed blank button
    expect(sel(el, "txt").textContent).toBe("L-txt");
  });

  it("iconOnly keeps a toggle's aria-pressed and a select's name", () => {
    const el = mountWith({
      iconOnly: true,
      clusters: [
        {
          label: "A",
          controls: [
            btn("t", { kind: "toggle", icon: ico, active: true }),
            { id: "s", label: "Sort", kind: "select", icon: ico, value: "a", options: [{ value: "a", label: "A" }] },
          ],
        },
      ],
    });
    expect(sel(el, "t").getAttribute("aria-pressed")).toBe("true");
    expect(sel(el, "s").getAttribute("aria-label")).toBe("Sort");
    expect(el.querySelector(".kb-viewbar__field-label")).toBeNull();
  });

  it("an icon renders on select and segment controls too", () => {
    const el = mountWith({
      clusters: [
        {
          label: "A",
          controls: [
            { id: "s", label: "Sort", kind: "select", icon: ico, value: "a", options: [{ value: "a", label: "A" }] },
            { id: "g", label: "Dir", kind: "segment", icon: ico, value: "a", options: [{ value: "a", label: "A" }] },
          ],
        },
      ],
    });
    expect(el.querySelectorAll("[data-ico]").length).toBe(2);
    expect(el.querySelector(".kb-viewbar__field-label")!.textContent).toBe("Sort");
  });

  it("hideLegends keeps the legend for assistive tech but paints it away", () => {
    const el = mountWith({ hideLegends: true, clusters: [{ label: "Tools", controls: [btn("a")] }] });
    const lg = el.querySelector("legend")!;
    expect(lg.textContent).toBe("Tools");
    expect(lg.className).toContain("kb-viewbar__sr");
  });

  it("moreIcon replaces the More text with an icon trigger that keeps its name", () => {
    const el = mountWith({ moreIcon: ico, moreLabel: "More tools", maxVisible: 1, clusters: [{ label: "A", controls: [btn("a"), btn("b")] }] });
    const more = el.querySelector<HTMLElement>("[data-kb-viewbar-more]")!;
    expect(more.textContent).toBe("");
    expect(more.getAttribute("aria-label")).toBe("More tools");
    expect(more.getAttribute("title")).toBe("More tools");
    act(() => more.click());
    expect(el.querySelector("[role=menu]")).not.toBeNull();
  });

  it('overflow="sheet" opens the More menu in a MoreSheet and keeps controls addressable and working', () => {
    const onB = vi.fn();
    const onSort = vi.fn();
    const el = mountWith({
      overflow: "sheet",
      maxVisible: 1,
      clusters: [
        {
          label: "A",
          controls: [
            btn("a"),
            btn("b", { onSelect: onB }),
            { id: "sort", label: "Sort", kind: "select", value: "x", options: [{ value: "x", label: "X" }, { value: "y", label: "Y" }], onSelect: onSort },
          ],
        },
      ],
    });
    expect(el.querySelector("[data-kb-sheet]")).toBeNull();
    expect(el.querySelector("[role=menu]")).toBeNull();
    act(() => el.querySelector<HTMLElement>("[data-kb-viewbar-more]")!.click());
    expect(el.querySelector("[role=menu]")).toBeNull();
    expect(el.querySelector("[data-kb-sheet]")).not.toBeNull();
    change(sel(el, "sort") as HTMLSelectElement, "y");
    expect(onSort).toHaveBeenCalledWith("y");
    act(() => sel(el, "b").click());
    expect(onB).toHaveBeenCalledTimes(1);
    expect(el.querySelector("[data-kb-sheet]")).toBeNull();
  });

  it("triggers give one bar several icon buttons, each opening its own subset of clusters", () => {
    const onZoom = vi.fn();
    const el = mountWith({
      triggers: [
        { id: "view", icon: ico, label: "View", clusters: ["Layout"] },
        { id: "tune", icon: ico, label: "Tune", clusters: ["Zoom", "Colour"] },
      ],
      clusters: [
        { label: "Main", controls: [btn("main")] },
        { label: "Layout", controls: [btn("grid")] },
        { label: "Zoom", controls: [btn("zoom", { onSelect: onZoom })] },
        { label: "Colour", controls: [btn("hue")] },
      ],
    });
    // the clustered controls left the bar; the rest is untouched
    expect(sel(el, "main")).not.toBeNull();
    expect(el.querySelector("[data-kb-viewbar-control=grid]")).toBeNull();
    const triggers = el.querySelectorAll<HTMLElement>("[data-kb-viewbar-trigger]");
    expect([...triggers].map((t) => t.getAttribute("aria-label"))).toEqual(["View", "Tune"]);
    act(() => triggers[0].click());
    expect(sel(el, "grid")).not.toBeNull();
    expect(el.querySelector("[data-kb-viewbar-control=zoom]")).toBeNull();
    act(() => triggers[0].click());
    expect(el.querySelector("[data-kb-sheet]")).toBeNull();
    act(() => triggers[1].click());
    expect(el.querySelector("[data-kb-viewbar-control=grid]")).toBeNull();
    expect([...el.querySelectorAll(".kb-more__heading")].map((h) => h.textContent)).toEqual(["Zoom", "Colour"]);
    act(() => sel(el, "zoom").click());
    expect(onZoom).toHaveBeenCalledTimes(1);
  });
});

describe("ViewBar desktop opt-ins (DK-U0a)", () => {
  function mountWith(props: Partial<ViewBarProps> & Pick<ViewBarProps, "clusters">) {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root!.render(<ViewBar {...props} />));
    return host;
  }
  const ico = <svg data-ico="" />;
  const sel = (el: HTMLElement, id: string) => el.querySelector<HTMLElement>(`[data-kb-viewbar-control=${id}]`)!;

  it("a per-control iconOnly overrides the bar default in both directions", () => {
    const el = mountWith({
      clusters: [
        {
          label: "A",
          controls: [
            { id: "on", label: "On", kind: "button", icon: ico, iconOnly: true },
            { id: "plain", label: "Plain", kind: "button", icon: ico },
          ],
        },
      ],
    });
    // icon-only: the label is a visually-hidden span, never removed
    expect(sel(el, "on").querySelector(".kb-viewbar__sr")?.textContent).toBe("On");
    expect(sel(el, "on").getAttribute("aria-label")).toBe("On");
    expect(sel(el, "plain").getAttribute("aria-label")).toBeNull();
    expect(sel(el, "plain").textContent).toBe("Plain");

    const el2 = mountWith({
      iconOnly: true,
      clusters: [{ label: "A", controls: [{ id: "txt", label: "Txt", kind: "button", icon: ico, iconOnly: false }] }],
    });
    expect(sel(el2, "txt").textContent).toBe("Txt");
    expect(sel(el2, "txt").getAttribute("aria-label")).toBeNull();
  });

  it("an icon-only control with a badge reads 'Drafts 0': label, a space, an aria-hidden count", () => {
    const el = mountWith({
      iconOnly: true,
      clusters: [{ label: "A", controls: [{ id: "d", label: "Drafts", kind: "button", icon: ico, badge: 0 }] }],
    });
    const b = sel(el, "d");
    expect(b.textContent).toBe("Drafts 0");
    expect(b.getAttribute("aria-label")).toBe("Drafts");
    const badge = b.querySelector(".kb-viewbar__badge")!;
    expect(badge.getAttribute("aria-hidden")).toBe("true");
    expect(badge.textContent).toBe("0");
  });

  it("a text control with a badge shows the label then the badge", () => {
    const el = mountWith({ clusters: [{ label: "A", controls: [{ id: "d", label: "Drafts", kind: "button", badge: 3 }] }] });
    expect(sel(el, "d").textContent).toBe("Drafts 3");
  });

  it("bar-level iconOnly with no badge still draws no span (the 0a shape)", () => {
    const el = mountWith({ iconOnly: true, clusters: [{ label: "A", controls: [{ id: "g", label: "Go", kind: "button", icon: ico }] }] });
    expect(sel(el, "g").querySelector("span")).toBeNull();
  });

  it("lead renders inside the lead block after the title and the count", () => {
    const el = mountWith({
      title: "T",
      count: 2,
      lead: <em data-lead="">x</em>,
      clusters: [{ label: "A", controls: [{ id: "g", label: "Go", kind: "button" }] }],
    });
    const lead = el.querySelector(".kb-viewbar__lead")!;
    expect([...lead.children].map((c) => c.className || c.tagName.toLowerCase())).toEqual([
      "kb-viewbar__title",
      "kb-viewbar__count",
      "em",
    ]);
  });
});
