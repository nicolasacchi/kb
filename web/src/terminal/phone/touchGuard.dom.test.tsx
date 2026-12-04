// @vitest-environment jsdom
// SCROLLPIN - on the phone a drag that starts on the chrome is cancelled so the
// page never moves; a drag in the viewport or a read scroller is left alone.

import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { useTouchGuard } from "../useScrollPin";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
});

function Guarded(): ReturnType<typeof createElement> {
  const [el, setEl] = useState<HTMLDivElement | null>(null);
  useTouchGuard(el);
  return createElement(
    "div",
    { ref: setEl, "data-kb-term-root": "" },
    createElement("div", { className: "bar" }),
    createElement("div", { "data-kb-term-viewport": "" }, createElement("span", { className: "v" })),
    createElement("div", { className: "kb-term-read__scroll" }, createElement("p", { className: "r" })),
  );
}

function touchEvent(type: string, target: Element, touches: number): Event {
  const e = new Event(type, { bubbles: true, cancelable: true });
  const list = Array.from({ length: touches }, (_, i) => ({ identifier: i, target }));
  Object.defineProperty(e, "touches", { value: list });
  return e;
}

function drag(target: Element): Event {
  target.dispatchEvent(touchEvent("touchstart", target, 1));
  const move = touchEvent("touchmove", target, 1);
  target.dispatchEvent(move);
  target.dispatchEvent(touchEvent("touchend", target, 0));
  return move;
}

describe("useTouchGuard", () => {
  it("cancels a chrome drag but not a viewport or read-scroller drag", () => {
    const host = document.createElement("div");
    document.body.append(host);
    root = createRoot(host);
    act(() => root!.render(createElement(Guarded)));
    expect(drag(host.querySelector(".bar")!).defaultPrevented).toBe(true);
    expect(drag(host.querySelector(".v")!).defaultPrevented).toBe(false);
    expect(drag(host.querySelector(".r")!).defaultPrevented).toBe(false);
  });
});
