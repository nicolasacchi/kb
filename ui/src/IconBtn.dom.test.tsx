// @vitest-environment jsdom
// PH2-0A - the hoisted icon-only control: one name as aria-label AND title (the fine-pointer tooltip), the
// long-press label portalled out of any clipping ancestor, to the fullscreen element when one is active.

import { act, type ReactElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IconBtn, iconBtnClass } from "./IconBtn";
import { resetLongPressHintForTests } from "./useLongPressLabel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
beforeEach(() => {
  vi.useFakeTimers();
  resetLongPressHintForTests();
});
afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  vi.useRealTimers();
  Reflect.deleteProperty(document, "fullscreenElement");
});

function mount(node: ReactElement) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(node));
  return host;
}

const touch = (el: Element, type: string) =>
  act(() => {
    const ev = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: 10, clientY: 10 });
    Object.defineProperty(ev, "pointerType", { value: "touch" });
    el.dispatchEvent(ev);
  });
const hold = (el: Element) => {
  touch(el, "pointerdown");
  act(() => void vi.advanceTimersByTime(500));
};

describe("ui IconBtn", () => {
  it("title equals aria-label, and carries the testid and the caller's props", () => {
    const el = mount(<IconBtn label="Filter" testId="f" icon={<svg />} aria-pressed={true} />);
    const b = el.querySelector("button")!;
    expect(b.getAttribute("title")).toBe(b.getAttribute("aria-label"));
    expect(b.getAttribute("aria-label")).toBe("Filter");
    expect(b.getAttribute("data-testid")).toBe("f");
    expect(b.getAttribute("type")).toBe("button");
    expect(b.getAttribute("aria-pressed")).toBe("true");
  });

  it("titleText overrides only the title", () => {
    const el = mount(<IconBtn label="Sort" titleText="Sort (s)" icon={<svg />} />);
    const b = el.querySelector("button")!;
    expect(b.getAttribute("title")).toBe("Sort (s)");
    expect(b.getAttribute("aria-label")).toBe("Sort");
  });

  it("onHint fires exactly once, on the first long press only", () => {
    const onHint = vi.fn();
    const el = mount(<IconBtn label="Hide panel" icon={<svg />} onHint={onHint} />);
    const b = el.querySelector("button")!;
    hold(b);
    expect(onHint).toHaveBeenCalledTimes(1);
    touch(b, "pointerup");
    hold(b);
    expect(onHint).toHaveBeenCalledTimes(1);
  });

  it("a long press shows the label portalled to body, outside a clipping ancestor", () => {
    const el = mount(
      <div style={{ overflow: "hidden" }}>
        <IconBtn label="Hide panel" icon={<svg />} />
      </div>,
    );
    hold(el.querySelector("button")!);
    const label = document.querySelector(".kb-longlabel")!;
    expect(label.textContent).toBe("Hide panel");
    expect(label.parentElement).toBe(document.body);
  });

  it("the label goes to document.fullscreenElement when one is set", () => {
    const fs = document.createElement("div");
    document.body.appendChild(fs);
    Object.defineProperty(document, "fullscreenElement", { value: fs, configurable: true });
    const el = mount(<IconBtn label="Exit" icon={<svg />} />);
    hold(el.querySelector("button")!);
    expect(document.querySelector(".kb-longlabel")!.parentElement).toBe(fs);
    fs.remove();
  });

  it("the whole page in full screen: the label stays in <body>, never beside it under <html>", () => {
    Object.defineProperty(document, "fullscreenElement", { value: document.documentElement, configurable: true });
    const el = mount(<IconBtn label="Exit" icon={<svg />} />);
    hold(el.querySelector("button")!);
    expect(document.querySelector(".kb-longlabel")!.parentElement).toBe(document.body);
  });

  it("runs the caller's own handlers after the hook's", () => {
    const onClick = vi.fn();
    const onPointerDown = vi.fn();
    const el = mount(<IconBtn label="Go" icon={<svg />} onClick={onClick} onPointerDown={onPointerDown} />);
    touch(el.querySelector("button")!, "pointerdown");
    act(() => el.querySelector("button")!.click());
    expect(onPointerDown).toHaveBeenCalledTimes(1);
    expect(onClick).toHaveBeenCalledTimes(1);
  });
});

describe("ui IconBtn default markup is frozen (DK-U0a)", () => {
  it("renders exactly today's string for the default props", () => {
    expect(renderToString(<IconBtn label="Filter" icon={<i />} />)).toBe(
      '<button type="button" aria-label="Filter" title="Filter"><i></i></button>',
    );
    expect(renderToString(<IconBtn label="Filter" icon={<i />} testId="f" />)).toBe(
      '<button type="button" aria-label="Filter" title="Filter" data-testid="f"><i></i></button>',
    );
    expect(renderToString(<IconBtn label="Sort" titleText="Sort (s)" icon={<i />} aria-pressed={true} />)).toBe(
      '<button type="button" aria-label="Sort" title="Sort (s)" aria-pressed="true"><i></i></button>',
    );
    expect(renderToString(<IconBtn label="Go" icon={<i />} className="kb-viewbar__btn" disabled />)).toBe(
      '<button type="button" aria-label="Go" title="Go" class="kb-viewbar__btn" disabled=""><i></i></button>',
    );
  });
});

describe("ui IconBtn desktop props (DK-U0a)", () => {
  it("the name says the badge after the label, once; the title stays the label", () => {
    const b = mount(<IconBtn label="Inbox" icon={<i />} badge={3} />).querySelector("button")!;
    expect(b.getAttribute("aria-label")).toBe("Inbox, 3");
    expect(b.getAttribute("title")).toBe("Inbox");
    act(() => root!.render(<IconBtn label="comments, 3 open" icon={<i />} badge={3} />));
    expect(b.getAttribute("aria-label")).toBe("comments, 3 open");
    // "13" does not say "3".
    act(() => root!.render(<IconBtn label="Room 13" icon={<i />} badge={3} />));
    expect(b.getAttribute("aria-label")).toBe("Room 13, 3");
  });

  it("badge is an aria-hidden mark", () => {
    const el = mount(<IconBtn label="Inbox" icon={<i />} badge={3} />);
    const b = el.querySelector("button")!;
    const badge = b.querySelector(".kb-ibtn__badge")!;
    expect(badge.textContent).toBe("3");
    expect(badge.getAttribute("aria-hidden")).toBe("true");
    expect(b.className).toContain("kb-ibtn--badge");
  });

  it("tone and size add classes; default tone adds none", () => {
    const warn = mount(<IconBtn label="W" icon={<i />} tone="warn" size="sm" />).querySelector("button")!;
    expect(warn.className).toBe("kb-ibtn kb-ibtn--warn kb-ibtn--sm");
    act(() => root!.render(<IconBtn label="D" icon={<i />} tone="default" size="md" />));
    expect(host!.querySelector("button")!.hasAttribute("class")).toBe(false);
  });

  it("word is always in the DOM", () => {
    const b = mount(<IconBtn label="Find" word="Find" icon={<i />} />).querySelector("button")!;
    expect(b.querySelector(".kb-ibtn__word")!.textContent).toBe("Find");
    expect(b.className).toContain("kb-ibtn--word");
  });

  it("keys extend the title only; titleText is the base when both are set", () => {
    const a = mount(<IconBtn label="Search" keys="Ctrl+K" icon={<i />} />).querySelector("button")!;
    expect(a.getAttribute("title")).toBe("Search (Ctrl+K)");
    expect(a.getAttribute("aria-label")).toBe("Search");
    act(() => root!.render(<IconBtn label="Search" titleText="Find" keys="/" icon={<i />} />));
    expect(host!.querySelector("button")!.getAttribute("title")).toBe("Find (/)");
  });

  it("attrs spread as attributes and the caller's className is kept after the composed class", () => {
    const b = mount(<IconBtn label="X" icon={<i />} attrs={{ "data-kb-x": "1" }} tone="accent" className="mine" />).querySelector("button")!;
    expect(b.getAttribute("data-kb-x")).toBe("1");
    expect(b.className).toBe("kb-ibtn kb-ibtn--accent mine");
  });

  it("iconBtnClass is empty for defaults and passes a bare className through", () => {
    expect(iconBtnClass()).toBe("");
    expect(iconBtnClass({ tone: "default", size: "md" })).toBe("");
    expect(iconBtnClass({ className: "x" })).toBe("x");
    expect(iconBtnClass({ look: true })).toBe("kb-ibtn");
    expect(iconBtnClass({ tone: "warn", badge: 0 })).toBe("kb-ibtn kb-ibtn--warn kb-ibtn--badge");
  });
});

describe("kb-ibtn--badge is styled (DK-U0b)", () => {
  it("iconbtn.css has a rule for the badge modifier class", () => {
    const fs = (globalThis as any).process.getBuiltinModule("node:fs") as { readFileSync(path: string, enc: "utf8"): string };
    const path = decodeURIComponent(import.meta.url.replace(/^file:\/\//, "").replace(/[^/]*$/, "")) + "iconbtn.css";
    const css = fs.readFileSync(path, "utf8");
    expect(css).toMatch(/\.kb-ibtn--badge\s*\{[^}]*position:\s*relative/);
  });
});
