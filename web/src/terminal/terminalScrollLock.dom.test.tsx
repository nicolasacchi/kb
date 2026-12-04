// @vitest-environment jsdom
// SCROLLPIN - the page pin is ref-counted, scoped to the terminal's mount, and
// writes no inline style (so the Sheet's own body lock composes with it).

import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { SCROLLPIN_ATTR, acquireTerminalScrollLock, scrollLockCount } from "./terminalScrollLock";
import { useTerminalScrollLock } from "./useScrollPin";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  document.body.innerHTML = "";
  document.body.removeAttribute("style");
});

function Shell(): ReturnType<typeof createElement> {
  const ref = useRef<HTMLElement | null>(null);
  useTerminalScrollLock(ref);
  return createElement("section", { ref, className: "kb-termshell" });
}

describe("terminalScrollLock", () => {
  it("is ref-counted: two holders, the attribute leaves with the last", () => {
    const a = acquireTerminalScrollLock();
    const b = acquireTerminalScrollLock();
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(true);
    a();
    a(); // a double release is a no-op
    expect(scrollLockCount(document.documentElement)).toBe(1);
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(true);
    b();
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(false);
  });

  it("writes no inline style, so a Sheet body lock keeps its own previous value", () => {
    document.body.style.overflow = "scroll";
    const release = acquireTerminalScrollLock(document.body);
    expect(document.body.style.overflow).toBe("scroll");
    release();
    expect(document.body.style.overflow).toBe("scroll");
  });

  it("pins the document and the routed view on mount and releases both on unmount", () => {
    const view = document.createElement("section");
    view.className = "view";
    const mount = document.createElement("div");
    view.append(mount);
    document.body.append(view);
    root = createRoot(mount);
    act(() => root!.render(createElement(Shell)));
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(true);
    expect(view.hasAttribute(SCROLLPIN_ATTR)).toBe(true);
    act(() => root!.unmount());
    root = null;
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(false);
    expect(view.hasAttribute(SCROLLPIN_ATTR)).toBe(false);
  });

  it("survives a StrictMode-style double mount and leaves other views untouched", () => {
    const other = document.createElement("section");
    other.className = "view";
    document.body.append(other);
    const a = acquireTerminalScrollLock(document.documentElement);
    a();
    const b = acquireTerminalScrollLock(document.documentElement);
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(true);
    expect(other.hasAttribute(SCROLLPIN_ATTR)).toBe(false);
    b();
    expect(document.documentElement.hasAttribute(SCROLLPIN_ATTR)).toBe(false);
  });
});
