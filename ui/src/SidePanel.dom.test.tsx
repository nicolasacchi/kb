// @vitest-environment jsdom
// The shared side panel: its strip of tabs, its one body, the closed strip and the parts a body is made of.
// Run by both apps (React 19 and 18), so with `react-dom/client` alone.
import { act, useLayoutEffect, useRef, useState, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PanelBody, PanelFold, PanelHandle, PanelMini, PanelRows, PanelSection, PanelTabs, ROWS_SHOWN, type PanelTab } from "./SidePanel";
import { LONG_PRESS_MS } from "./useLongPressLabel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  vi.useRealTimers();
});
function mount(node: ReactElement): HTMLElement {
  act(() => root?.unmount());
  host?.remove();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}
const click = (el: Element | null | undefined): void => act(() => (el as HTMLElement).click());
const key = (el: Element, k: string, init: KeyboardEventInit = {}): boolean => {
  let went = true;
  act(() => {
    went = el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init }));
  });
  return went;
};

const icon = <svg aria-hidden="true" />;
const some = (n: number): PanelTab<string>[] => Array.from({ length: n }, (_, i) => ({ id: `t${i}`, label: `Tab ${i}`, icon }));
const tabsOf = (el: ParentNode): HTMLElement[] => [...el.querySelectorAll<HTMLElement>('[role="tab"]')];

/** The panel as a page holds it. */
function Panel({ tabs, start = tabs[0]?.id ?? "", seen, ...rest }: { tabs: PanelTab<string>[]; start?: string; seen?: (id: string) => void; end?: ReactElement; longPress?: boolean; className?: string }): ReactElement {
  const [active, setActive] = useState(start);
  return (
    <>
      <PanelTabs
        tabs={tabs}
        active={active}
        onSelect={(id) => {
          seen?.(id);
          setActive(id);
        }}
        idBase="p"
        label="Panels"
        {...rest}
      />
      <PanelBody idBase="p" active={active}>
        {active}
      </PanelBody>
    </>
  );
}

describe("PanelTabs", () => {
  it("the open tab shows its name; the others are an icon, with the name in the tooltip and the accessible name", () => {
    const el = mount(<Panel tabs={some(3)} start="t1" />);
    const tabs = tabsOf(el);
    expect(tabs.map((t) => t.textContent)).toEqual(["", "Tab 1", ""]);
    expect(tabs.map((t) => t.getAttribute("aria-label"))).toEqual(["Tab 0", null, "Tab 2"]);
    expect(tabs.map((t) => t.title)).toEqual(["Tab 0", "Tab 1", "Tab 2"]);
    expect(tabs.map((t) => t.getAttribute("aria-selected"))).toEqual(["false", "true", "false"]);
    expect(tabs.map((t) => t.tabIndex)).toEqual([-1, 0, -1]);
    const body = el.querySelector('[role="tabpanel"]')!;
    expect(body.id).toBe(tabs[1].getAttribute("aria-controls"));
    expect(body.getAttribute("aria-labelledby")).toBe(tabs[1].id);
  });

  it("a count is in the name and on the tab: on the icon while it is closed, after the name while it is open", () => {
    const tabs: PanelTab<string>[] = [
      { id: "a", label: "Board", icon, badge: 9, useBadge: () => 3, badgeAttrs: { "data-n": "a" } },
      { id: "b", label: "Comments", icon, badge: 2, badgeWord: "open" },
      { id: "c", label: "Files", icon, badge: 0 },
    ];
    const el = mount(<Panel tabs={tabs} />);
    const [a, b, c] = tabsOf(el);
    expect(a.getAttribute("aria-label")).toBe("Board, 3 pending");
    expect(b.getAttribute("aria-label")).toBe("Comments, 2 open");
    expect(c.getAttribute("aria-label")).toBe("Files");
    expect(c.querySelector(".kb-panel__badge")).toBeNull();
    const open = el.querySelector('[data-n="a"]')!;
    expect(open.textContent).toBe("3");
    expect(open.previousElementSibling?.className).toBe("kb-panel__tab-label");
    expect(b.querySelector(".kb-panel__tab-icon > .kb-panel__badge")?.textContent).toBe("2");
  });

  it("a count of what goes on has its own word and the calm tone, open, closed and in the closed panel", () => {
    const tabs: PanelTab<string>[] = [
      { id: "a", label: "Agents", icon, badge: 3, badgeWord: "running", badgeTone: "ok" },
      { id: "b", label: "Board", icon, badge: 1 },
    ];
    const tones = (el: ParentNode): (string | undefined)[] => [...el.querySelectorAll<HTMLElement>(".kb-panel__badge")].map((b) => b.dataset.tone);
    const el = mount(<Panel tabs={tabs} />);
    expect(tabsOf(el).map((t) => t.getAttribute("aria-label"))).toEqual(["Agents, 3 running", "Board, 1 pending"]);
    expect(tones(el)).toEqual(["ok", "warn"]);
    click(tabsOf(el)[1]);
    expect(tones(el)).toEqual(["ok", "warn"]);
    const mini = mount(<PanelMini id="m" label="Panels" tabs={tabs} onOpenTab={() => {}} onExpand={() => {}} />);
    expect(mini.querySelector('[aria-label="Open Agents, 3 running"]')).not.toBeNull();
    expect(tones(mini)).toEqual(["ok", "warn"]);
  });

  it("a live mark comes from the tab's own hook, on the strip and on the closed panel; a fixed one wins over it", () => {
    let on = true;
    const useMark = () => (on ? { tone: "new" as const, text: "new files" } : undefined);
    const tabs: PanelTab<string>[] = [
      { id: "a", label: "About", icon },
      { id: "b", label: "Files", icon, useMark },
      { id: "c", label: "Links", icon, useMark, mark: { tone: "err", text: "not saved" } },
    ];
    const names = (el: HTMLElement, what: string) => [...el.querySelectorAll(what)].map((t) => t.getAttribute("aria-label"));
    expect(names(mount(<Panel tabs={tabs} />), '[role="tab"]')).toEqual([null, "Files, new files", "Links, not saved"]);
    const mini = <PanelMini label="Panels" tabs={tabs} onOpenTab={() => {}} onExpand={() => {}} />;
    expect(names(mount(mini), ".kb-panel__mini-tabs button")).toEqual(["Open About", "Open Files, new files", "Open Links, not saved"]);
    on = false;
    expect(names(mount(mini), ".kb-panel__mini-tabs button")).toEqual(["Open About", "Open Files", "Open Links, not saved"]);
  });

  it("a mark is a dot with its words in the name and in the tooltip, on the open tab too", () => {
    const tabs: PanelTab<string>[] = [
      { id: "a", label: "About", icon, mark: { tone: "err", text: "not saved" } },
      { id: "b", label: "Links", icon, badge: 1, mark: { tone: "warn", text: "moved" } },
    ];
    const el = mount(<Panel tabs={tabs} />);
    expect(tabsOf(el).map((t) => t.getAttribute("aria-label"))).toEqual(["About, not saved", "Links, 1 pending, moved"]);
    expect(tabsOf(el).map((t) => t.title)).toEqual(["About, not saved", "Links, moved"]);
    expect([...el.querySelectorAll<HTMLElement>(".kb-panel__mark")].map((m) => m.dataset.tone)).toEqual(["err", "warn"]);
  });

  it("Left and Right go round, Home and End to the ends: they open the tab and the focus goes along", () => {
    const seen: string[] = [];
    const el = mount(<Panel tabs={some(3)} seen={(id) => seen.push(id)} />);
    const at = (i: number): HTMLElement => tabsOf(el)[i];
    at(0).focus();
    for (const [k, i] of [["ArrowLeft", 2], ["ArrowRight", 0], ["ArrowRight", 1], ["End", 2], ["Home", 0]] as const) {
      expect(key(document.activeElement!, k), k).toBe(false);
      expect(document.activeElement, k).toBe(at(i));
      expect(at(i).getAttribute("aria-selected"), k).toBe("true");
    }
    expect(seen).toEqual(["t2", "t0", "t1", "t2", "t0"]);
  });

  it("Up and Down, a modifier and a control that is no tab do nothing; the open tab pressed again neither", () => {
    const seen: string[] = [];
    const tabs = some(3);
    tabs[0].icon = <span className="inner" />;
    const el = mount(<Panel tabs={tabs} seen={(id) => seen.push(id)} end={<button type="button">Shrink</button>} />);
    const first = tabsOf(el)[0];
    expect(key(first, "ArrowDown")).toBe(true);
    expect(key(first, "ArrowUp")).toBe(true);
    for (const m of ["ctrlKey", "metaKey", "altKey", "shiftKey"]) expect(key(first, "ArrowRight", { [m]: true }), m).toBe(true);
    expect(key(el.querySelector(".inner")!, "ArrowRight")).toBe(true);
    expect(key(el.querySelector(".kb-panel__strip-end button")!, "End")).toBe(true);
    click(first);
    expect(seen).toEqual([]);
  });

  it("`end` stands after the tablist, not in it; without it the tablist has no box around it", () => {
    let el = mount(<Panel tabs={some(2)} className="mine" end={<button type="button">Shrink</button>} />);
    const list = el.querySelector('[role="tablist"]')!;
    expect(list.classList.contains("mine")).toBe(true);
    expect(list.children).toHaveLength(2);
    expect(list.nextElementSibling?.textContent).toBe("Shrink");
    el = mount(<Panel tabs={some(2)} />);
    expect(el.querySelector('[role="tablist"]')!.parentElement).toBe(el);
  });

  it("a long press shows a closed tab's name, one with a count as well", () => {
    vi.useFakeTimers();
    const tabs = some(3);
    tabs[2].badge = 4;
    const press = (el: Element): void => {
      const e = new Event("pointerdown", { bubbles: true });
      Object.assign(e, { pointerType: "touch", clientX: 5, clientY: 5 });
      act(() => void el.dispatchEvent(e));
      act(() => void vi.advanceTimersByTime(LONG_PRESS_MS));
    };
    let el = mount(<Panel tabs={tabs} longPress />);
    press(tabsOf(el)[2]);
    expect(document.body.querySelector(":scope > .kb-longlabel")?.textContent).toBe("Tab 2, 4 pending");
    expect(tabsOf(el)[2].querySelector(".kb-panel__badge")?.getAttribute("data-count")).toBe("4");
    el = mount(<Panel tabs={tabs} />);
    press(tabsOf(el)[2]);
    expect(document.querySelector(".kb-longlabel")).toBeNull();
  });

  it.each([0, 3, 6, 8])("draws %i tabs", (n) => {
    const el = mount(<Panel tabs={some(n)} />);
    expect(tabsOf(el)).toHaveLength(n);
    expect(el.querySelectorAll('[aria-selected="true"]')).toHaveLength(n === 0 ? 0 : 1);
    const mini = mount(<PanelMini id="m" label="Panels" tabs={some(n)} onOpenTab={() => {}} onExpand={() => {}} />);
    expect(mini.querySelectorAll(".kb-panel__mini-tabs > button")).toHaveLength(n);
    // The divider belongs to the tabs.
    expect(mini.querySelectorAll(".kb-panel__mini-tabs")).toHaveLength(n === 0 ? 0 : 1);
  });
});

describe("PanelBody", () => {
  it("another tab starts at the top, in the same element; the same tab drawn again stays where it was", () => {
    const draw = (active: string, text: string): ReactElement => (
      <PanelBody idBase="p" active={active} className="mine">
        {text}
      </PanelBody>
    );
    const el = mount(draw("a", "one"));
    const body = el.querySelector<HTMLElement>('[role="tabpanel"]')!;
    expect(body.className).toBe("kb-panel__body mine");
    body.scrollTop = 80;
    act(() => root!.render(draw("a", "two")));
    expect(body.scrollTop).toBe(80);
    act(() => root!.render(draw("b", "three")));
    expect(el.querySelector('[role="tabpanel"]')).toBe(body);
    expect(body.scrollTop).toBe(0);
  });

  it("a body that goes to one of its rows by itself has the last word", () => {
    function Goes(): ReactElement {
      const me = useRef<HTMLDivElement>(null);
      useLayoutEffect(() => {
        me.current!.parentElement!.scrollTop = 40;
      }, []);
      return <div ref={me} />;
    }
    const draw = (active: string): ReactElement => (
      <PanelBody idBase="p" active={active}>
        {active === "b" ? <Goes /> : null}
      </PanelBody>
    );
    const el = mount(draw("a"));
    act(() => root!.render(draw("b")));
    expect(el.querySelector('[role="tabpanel"]')!.scrollTop).toBe(40);
  });

  it("`fill` marks a body with a scroller of its own", () => {
    const el = mount(
      <PanelBody idBase="p" active="a" fill>
        x
      </PanelBody>,
    );
    expect(el.querySelector('[role="tabpanel"]')!.className).toBe("kb-panel__body kb-panel__body--fill");
  });
});

describe("PanelMini", () => {
  const tabs: PanelTab<string>[] = [
    { id: "a", label: "Board", icon, badge: 3, attrs: { "data-x": "tab-a" }, badgeAttrs: { "data-x": "badge-a" } },
    { id: "b", label: "Files", icon, attrs: { "data-x": "tab-b" } },
  ];
  it("opens the panel on the tab pressed, and Expand on the one it had; the page's own part stands between", () => {
    const opened = vi.fn();
    const expand = vi.fn();
    const el = mount(<PanelMini id="m" label="Panels, compact" tabs={tabs} onOpenTab={opened} onExpand={expand} top={<b>top</b>} attrs={{ "data-x": "mini" }} />);
    const strip = el.querySelector("aside")!;
    expect([strip.id, strip.getAttribute("aria-label"), strip.dataset.x]).toEqual(["m", "Panels, compact", "mini"]);
    expect([...strip.firstElementChild!.children].map((c) => c.tagName)).toEqual(["BUTTON", "B", "DIV"]);
    const [exp, a, b] = el.querySelectorAll("button");
    expect([exp, a, b].map((x) => x.getAttribute("aria-label"))).toEqual(["Expand panels", "Open Board, 3 pending", "Open Files"]);
    click(b);
    expect(opened.mock.calls).toEqual([["b"]]);
    click(exp);
    expect(expand).toHaveBeenCalledTimes(1);
    expect(a.dataset.x).toBe("tab-a");
  });

  it("tabAttrs and badgeAttrs stand in place of the tab's own", () => {
    const el = mount(<PanelMini id="m" label="Panels" tabs={tabs} onOpenTab={() => {}} onExpand={() => {}} tabAttrs={(t) => ({ "data-y": t.id })} badgeAttrs={(t) => ({ "data-z": t.id })} />);
    expect(el.querySelector("[data-x]")).toBeNull();
    expect(el.querySelector('[data-y="a"] [data-z="a"]')?.textContent).toBe("3");
    expect(el.querySelector('[data-y="b"] [data-z]')).toBeNull();
  });

  it("has Hide, at its foot, only for a page that can hide it", () => {
    const hide = vi.fn();
    const draw = (onHide?: () => void): ReactElement => <PanelMini id="m" label="Panels" tabs={tabs} onOpenTab={() => {}} onExpand={() => {}} onHide={onHide} />;
    expect(mount(draw()).querySelector('[aria-label="Hide panels"]')).toBeNull();
    const last = mount(draw(hide)).querySelector(".kb-panel__mini-scroll")!.lastElementChild;
    expect(last?.getAttribute("aria-label")).toBe("Hide panels");
    click(last);
    expect(hide).toHaveBeenCalledTimes(1);
  });
});

describe("the parts of a body", () => {
  it("PanelHandle: one button that says what a press does, with the open tab's name where it is given", () => {
    const toggle = vi.fn();
    const el = mount(<PanelHandle open onToggle={toggle} label="Hide panels" controls="sheet" name="Files" attrs={{ "data-x": "h" }} className="mine" />);
    const b = el.querySelector("button")!;
    expect([b.getAttribute("aria-expanded"), b.getAttribute("aria-controls"), b.getAttribute("aria-label"), b.dataset.x]).toEqual(["true", "sheet", "Hide panels", "h"]);
    expect(b.classList.contains("mine")).toBe(true);
    expect(b.querySelector(".kb-panel__handle-name")?.textContent).toBe("Files");
    click(b);
    expect(toggle).toHaveBeenCalledTimes(1);
    expect(mount(<PanelHandle open={false} onToggle={toggle} label="Show panels" controls="sheet" />).textContent).toBe("");
    // A number on it is for the eye; the label says it in words.
    const count = (badge: number) => mount(<PanelHandle open={false} onToggle={toggle} label="Show panels" controls="sheet" badge={badge} />).querySelector(".kb-panel__handle-count");
    expect([count(2)?.textContent, count(2)?.getAttribute("aria-hidden"), count(0)]).toEqual(["2", "true", null]);
  });

  it("PanelSection: named by its heading, with a note and an action beside it when there are any", () => {
    const el = mount(
      <PanelSection title="Related" note="3" action={<a href="#all">All</a>} attrs={{ "data-x": "s" }}>
        body
      </PanelSection>,
    );
    const s = el.querySelector("section")!;
    expect(document.getElementById(s.getAttribute("aria-labelledby")!)?.textContent).toBe("Related");
    expect(s.dataset.x).toBe("s");
    expect(s.querySelector(".kb-panel__head")?.textContent).toBe("Related3All");
    expect(mount(<PanelSection title="Plain">body</PanelSection>).querySelector("section")!.firstElementChild?.tagName).toBe("H3");
  });

  const rows = (n: number, step?: number): ReactElement => (
    <PanelRows
      items={Array.from({ length: n }, (_, i) => i)}
      what="files"
      testId="rows"
      after={<i>after</i>}
      step={step}
      row={(i) => (
        <li key={i}>
          <button type="button">{`row ${i}`}</button>
        </li>
      )}
    />
  );
  const more = (el: ParentNode): HTMLElement | null => el.querySelector('[data-act="more"]');
  const count = (el: ParentNode): number => el.querySelectorAll('[data-testid="rows"] > li').length;

  it("PanelRows: five rows, then all of them, and the focus goes to the first new one", () => {
    expect(ROWS_SHOWN).toBe(5);
    const el = mount(rows(12));
    expect(count(el)).toBe(5);
    expect(more(el)?.textContent).toBe("Show 7 more");
    expect(more(el)?.getAttribute("aria-label")).toBe("Show 7 more files");
    expect(el.querySelector("i")).toBeNull();
    click(more(el));
    expect(count(el)).toBe(12);
    expect(more(el)).toBeNull();
    expect(el.querySelector("i")).not.toBeNull();
    expect(document.activeElement?.textContent).toBe("row 5");
    expect(more(mount(rows(5)))).toBeNull();
  });

  it("PanelRows with `step`: at most that many with each press, and the focus each time on the first new one", () => {
    const el = mount(rows(12, 4));
    expect(more(el)?.textContent).toBe("Show 4 more");
    click(more(el));
    expect(count(el)).toBe(9);
    expect(document.activeElement?.textContent).toBe("row 5");
    expect(more(el)?.textContent).toBe("Show 3 more");
    click(more(el));
    expect(count(el)).toBe(12);
    expect(document.activeElement?.textContent).toBe("row 9");
    expect(more(el)).toBeNull();
  });

  it("PanelRows of plain text: the focus goes to the first new row itself, never back to the page", () => {
    const el = mount(<PanelRows items={[0, 1, 2, 3, 4, 5, 6]} what="files" testId="rows" row={(i) => <li key={i}>{`row ${i}`}</li>} />);
    more(el)!.focus();
    click(more(el));
    expect(count(el)).toBe(7);
    expect(document.activeElement?.textContent).toBe("row 5");
    // Reached by the press only: it is no stop of the Tab key.
    expect((document.activeElement as HTMLElement).tabIndex).toBe(-1);
  });

  it("PanelFold: its body is on the page only while it is open, and the page decides", () => {
    const asked = vi.fn();
    const draw = (open: boolean): ReactElement => (
      <PanelFold title="Details" testId="fold" open={open} onOpen={asked}>
        <p>inside</p>
      </PanelFold>
    );
    const el = mount(draw(false));
    expect(el.querySelector("p")).toBeNull();
    click(el.querySelector("summary"));
    expect(asked.mock.calls).toEqual([[true]]);
    expect(el.querySelector("p")).toBeNull();
    act(() => root!.render(draw(true)));
    expect(el.querySelector("p")?.textContent).toBe("inside");
  });
});

// jsdom has no layout: what the frame promises of its boxes is pinned as source.
describe("sidepanel.css", () => {
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
  const here = decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, ""));
  const css = fs.readFileSync(`${here}sidepanel.css`, "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const body = (sel: string): string => {
    const i = css.indexOf(`${sel} {`);
    return i < 0 ? "" : css.slice(i, css.indexOf("}", i));
  };

  it("the tabs and the handle keep their place: only the body scrolls, and `fill` leaves that to its content", () => {
    for (const sel of [".kb-panel__strip", ".kb-panel__tabs", ".kb-panel__handle"]) expect(body(sel), sel).toMatch(/flex:\s*none/);
    expect(body(".kb-panel__body")).toMatch(/overflow-y:\s*auto/);
    expect(body(".kb-panel__body")).toMatch(/min-height:\s*0/);
    expect(body(".kb-panel__body--fill")).toMatch(/overflow:\s*hidden/);
    expect(body(".kb-panel__body--fill")).toMatch(/padding:\s*0/);
  });

  it("a tight strip: edge to edge, a closed one 24 px at the least, the open one as wide as its name with its count on the corner", () => {
    const tight = ".kb-panel__tabs[data-tight]";
    expect(body(tight)).toMatch(/gap:\s*0;/);
    expect(body(`${tight} > .kb-panel__tab`)).toMatch(/min-width:\s*24px;/);
    expect(body(`${tight} > .kb-panel__tab[aria-selected="true"]`)).toMatch(/flex:\s*0 1 auto;/);
    // After the base rule, so that it also moves the open tab's count, which follows the name in a shorter strip.
    expect(css.indexOf(`${tight} .kb-panel__badge {`)).toBeGreaterThan(css.indexOf(".kb-panel__badge--inline"));
    expect(body(`${tight} .kb-panel__badge`)).toMatch(/position:\s*absolute;\s*right:\s*-1px;/);
    // In a 300 px panel the open tab is its name alone.
    expect(css).toMatch(/@container \(max-width: 320px\) \{[^@]*\.kb-panel__tab-icon \{\s*display: none;/);
  });

  it("six tabs of 44 px fit a 320 px screen with the strip's sides: the last tab's count stands clear of the edge", () => {
    expect(body(".kb-panel__tabs")).toMatch(/padding:\s*var\(--pad-1\);/);
    // Eight tabs needed that room, so below 400 px the strip had no sides.
    expect(css).not.toMatch(/@media \(max-width: 399px\)/);
  });

  it("a count is in the waiting tone, and in the calm one only when the tab says so", () => {
    expect(body(".kb-panel__badge")).toMatch(/--panel-count-tone:\s*var\(--warn\);/);
    expect(body('.kb-panel__badge[data-tone="ok"]')).toMatch(/--panel-count-tone:\s*var\(--ok\);/);
  });

  it("no monospace: neither from the page around the panel nor in a text area", () => {
    expect(body(":where(.kb-panel)")).toMatch(/font-family:\s*var\(--font-sans\)/);
    expect(body("textarea.kb-panel__field")).toMatch(/font-family:\s*inherit/);
  });

  it("the page sets the sizes: three variables, on a rule that any class of the page outweighs", () => {
    const box = body(":where(.kb-panel)");
    expect(box).toMatch(/--panel-fs:\s*var\(--fs-sm\);\s*--panel-fs-small:\s*var\(--fs-xs\);\s*--panel-btn-h:\s*auto;/);
    expect(css).not.toMatch(/(?:^|[},])\s*\.kb-panel\s*[,{]/);
    expect(css).not.toMatch(/font-size:\s*[0-9]|#[0-9a-f]{3,8}\b|z-index/i);
  });
});
