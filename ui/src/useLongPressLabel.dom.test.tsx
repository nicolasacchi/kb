// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  LONG_PRESS_HINT_KEY,
  LongPressLabelView,
  resetLongPressHintForTests,
  takeLongPressHint,
  useLongPressLabel,
} from "./useLongPressLabel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function Harness() {
  const { bind, label } = useLongPressLabel();
  return createElement(
    "div",
    null,
    createElement("button", { id: "icon", "aria-label": "Hide panel", ...bind }),
    createElement("button", { id: "text", "aria-label": "Send", ...bind }, "Send"),
    createElement("div", { className: "xterm" }, createElement("button", { id: "xt", "aria-label": "In xterm", ...bind })),
    createElement("div", { contentEditable: true }, createElement("button", { id: "ce", "aria-label": "Editable", ...bind })),
    createElement("button", { id: "nolabel", ...bind }),
    createElement(LongPressLabelView, { label }),
  );
}

let root: Root;
let host: HTMLElement;

beforeEach(() => {
  vi.useFakeTimers();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root.render(createElement(Harness)));
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.useRealTimers();
});

const $ = (id: string) => host.querySelector<HTMLElement>(`#${id}`)!;
const status = () => host.querySelector('[role="status"].kb-longlabel');

function fire(el: Element, type: string, o: { pointerType?: string; x?: number; y?: number } = {}) {
  const ev = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: o.x ?? 10, clientY: o.y ?? 10 });
  Object.defineProperty(ev, "pointerType", { value: o.pointerType ?? "touch" });
  act(() => {
    el.dispatchEvent(ev);
  });
  return ev;
}
const tick = (ms: number) => act(() => void vi.advanceTimersByTime(ms));

describe("useLongPressLabel", () => {
  it("shows nothing at 499 ms and the aria-label at 500 ms", () => {
    fire($("icon"), "pointerdown");
    tick(499);
    expect(status()).toBeNull();
    tick(1);
    expect(status()?.textContent).toBe("Hide panel");
  });

  it("cancels on a move beyond 8 px but not within it", () => {
    fire($("icon"), "pointerdown");
    fire($("icon"), "pointermove", { x: 14, y: 10 });
    tick(500);
    expect(status()).not.toBeNull();
    fire($("icon"), "pointerup");
    tick(1500);
    expect(status()).toBeNull();

    fire($("icon"), "pointerdown");
    fire($("icon"), "pointermove", { x: 40, y: 10 });
    tick(600);
    expect(status()).toBeNull();
  });

  it("cancels on scroll", () => {
    fire($("icon"), "pointerdown");
    tick(300);
    act(() => void window.dispatchEvent(new Event("scroll")));
    tick(600);
    expect(status()).toBeNull();
  });

  it("cancels on pointercancel and on pointerup", () => {
    fire($("icon"), "pointerdown");
    tick(300);
    fire($("icon"), "pointercancel");
    tick(600);
    expect(status()).toBeNull();

    fire($("icon"), "pointerdown");
    tick(300);
    fire($("icon"), "pointerup");
    tick(600);
    expect(status()).toBeNull();
  });

  it("never shows on a text control, inside xterm, in an editable region, without a label, or for a mouse", () => {
    for (const id of ["text", "xt", "ce", "nolabel"]) {
      fire($(id), "pointerdown");
      tick(700);
      expect(status(), id).toBeNull();
      fire($(id), "pointerup");
    }
    fire($("icon"), "pointerdown", { pointerType: "mouse" });
    tick(700);
    expect(status()).toBeNull();
  });

  it("suppresses the context menu for the whole touch press on an eligible control, never after the lift or on others", () => {
    // Android raises its own menu at about 500 ms, maybe just before the timer.
    fire($("icon"), "pointerdown");
    expect(fire($("icon"), "contextmenu").defaultPrevented).toBe(true);
    tick(500);
    expect(fire($("icon"), "contextmenu").defaultPrevented).toBe(true);
    fire($("icon"), "pointerup");
    expect(fire($("icon"), "contextmenu").defaultPrevented).toBe(true); // label still shown
    tick(1500);
    expect(fire($("icon"), "contextmenu").defaultPrevented).toBe(false);

    fire($("text"), "pointerdown");
    expect(fire($("text"), "contextmenu").defaultPrevented).toBe(false);
    fire($("text"), "pointerup");
    fire($("icon"), "pointerdown", { pointerType: "mouse" });
    expect(fire($("icon"), "contextmenu").defaultPrevented).toBe(false);
  });

  it("a scroll while the finger is still down hides a shown label instead of leaving it adrift", () => {
    fire($("icon"), "pointerdown");
    tick(500);
    expect(status()).not.toBeNull();
    act(() => void window.dispatchEvent(new Event("scroll")));
    expect(status()).toBeNull();
    fire($("icon"), "pointerup");
    tick(1500);
    expect(status()).toBeNull();
  });

  it("an injected ms is honoured", () => {
    function Fast() {
      const { bind, label } = useLongPressLabel({ ms: 100 });
      return createElement("div", null, createElement("button", { id: "f", "aria-label": "Fast", ...bind }), createElement(LongPressLabelView, { label }));
    }
    act(() => root.render(createElement(Fast)));
    fire($("f"), "pointerdown");
    tick(100);
    expect(status()?.textContent).toBe("Fast");
  });

  it("the label view renders nothing for null and a status role for a label", () => {
    expect(renderToString(createElement(LongPressLabelView, { label: null }))).toBe("");
    const out = renderToString(createElement(LongPressLabelView, { label: { text: "T", x: 1, y: 2 } }));
    expect(out).toContain('role="status"');
    expect(out).toContain("kb-longlabel");
  });
});

describe("useLongPressLabel one-time hint (PH2-0A)", () => {
  const onHint = vi.fn();
  function HintHarness() {
    const { bind, label } = useLongPressLabel({ onHint });
    return createElement(
      "div",
      null,
      createElement("button", { id: "a", "aria-label": "Alpha", ...bind }),
      createElement("button", { id: "b", "aria-label": "Beta", ...bind }),
      createElement(LongPressLabelView, { label }),
    );
  }
  const hold = (id: string) => {
    fire($(id), "pointerdown");
    tick(500);
    fire($(id), "pointerup");
    tick(1500);
  };

  it("fires once for the first shown label, sets a browser-local flag, and never again", () => {
    resetLongPressHintForTests();
    onHint.mockClear();
    act(() => root.render(createElement(HintHarness)));
    fire($("a"), "pointerdown");
    tick(499);
    expect(onHint).not.toHaveBeenCalled();
    tick(1);
    expect(onHint).toHaveBeenCalledTimes(1);
    expect(localStorage.getItem(LONG_PRESS_HINT_KEY)).toBe("1");
    fire($("a"), "pointerup");
    tick(1500);
    hold("b");
    hold("a");
    expect(onHint).toHaveBeenCalledTimes(1);
  });

  it("stays silent when the flag is already set from an earlier visit", () => {
    resetLongPressHintForTests();
    localStorage.setItem(LONG_PRESS_HINT_KEY, "1");
    // a fresh page load: the in-memory guard is gone but the stored flag remains
    onHint.mockClear();
    act(() => root.render(createElement(HintHarness)));
    hold("a");
    expect(onHint).not.toHaveBeenCalled();
    localStorage.removeItem(LONG_PRESS_HINT_KEY);
  });

  it("a hook without onHint neither fires nor consumes the flag", () => {
    resetLongPressHintForTests();
    act(() => root.render(createElement(Harness)));
    hold("icon");
    expect(localStorage.getItem(LONG_PRESS_HINT_KEY)).toBeNull();
    expect(takeLongPressHint()).toBe(true);
    expect(takeLongPressHint()).toBe(false);
    resetLongPressHintForTests();
  });
});
