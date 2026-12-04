// @vitest-environment jsdom
// PHONEMIN: Find on the phone. The dock's Commands sheet offers it (through PhoneFindContext); the bar
// opens above the dock in Watch mode only, focuses its field, closes on Escape / Close, hands focus back
// to the direct-typing proxy only when that is on, and never writes a byte to the socket.
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PhoneTerminal, type PhoneMode, type PhoneTerm } from "./PhoneTerminal";
import { resetPhoneDirectPrefForTest, setPhoneDirectPref } from "./phoneDirectPref";
import { usePhoneFind } from "./phoneFind";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root | null = null;
let host: HTMLElement | null = null;
const LINES = ["one two", "two three", "three four"];

function fakeTerm() {
  const textarea = document.createElement("textarea");
  const el = document.createElement("div");
  el.className = "xterm";
  const screen = document.createElement("div");
  screen.className = "xterm-screen";
  el.appendChild(screen);
  const select = vi.fn();
  const term = {
    rows: 30,
    cols: 120,
    element: el,
    textarea,
    options: { fontSize: 12, disableStdin: false, scrollback: 20000 },
    buffer: {
      active: {
        viewportY: 0,
        baseY: 0,
        length: LINES.length,
        getLine: (y: number) => (LINES[y] === undefined ? undefined : { translateToString: () => LINES[y], isWrapped: false }),
      },
      normal: { length: 0, getLine: () => undefined },
    },
    open() {},
    scrollLines: vi.fn(),
    scrollToBottom: vi.fn(),
    onScroll: () => ({ dispose: () => {} }),
    select,
    clearSelection: vi.fn(),
  };
  return { term: term as unknown as PhoneTerm, select };
}

let mode: PhoneMode = "watch";
let setModeOuter: (m: PhoneMode) => void = () => {};
function Opener() {
  const find = usePhoneFind();
  return find ? createElement("button", { "data-testid": "probe-open-find", onClick: () => find.open() }, "find") : createElement("span", { "data-testid": "probe-no-find" });
}
function Harness(props: { term: PhoneTerm; send: (d: string) => boolean }) {
  const [m, setMode] = useState<PhoneMode>(mode);
  setModeOuter = setMode;
  return createElement(PhoneTerminal, {
    term: props.term,
    profile: { cols: 120, rows: 30 },
    hostRef: { current: null },
    mode: m,
    onMode: setMode,
    stream: { phase: "live", applied: 1, resets: 0, gaps: 0 },
    caption: "live",
    sendInput: props.send,
    renderDrive: () => createElement(Opener),
  });
}
function mount(send = vi.fn(() => true)) {
  const f = fakeTerm();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => root!.render(createElement(Harness, { term: f.term, send })));
  return { ...f, send };
}
const q = (id: string) => host!.querySelector(`[data-testid="${id}"]`) as HTMLElement | null;
const click = (id: string) => act(() => q(id)!.click());
const type = (v: string) => {
  const input = q("kb-term-phone-find-input") as HTMLInputElement;
  const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
  act(() => {
    set.call(input, v);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
};

// PHIN3: direct typing is on by default; this suite starts from the stored opt-out.
beforeEach(() => {
  window.localStorage.setItem("kb.term.phoneDirect", "0");
  resetPhoneDirectPrefForTest();
});

afterEach(() => {
  act(() => root?.unmount());
  host?.remove();
  root = host = null;
  mode = "watch";
  window.localStorage.clear();
  resetPhoneDirectPrefForTest();
});

describe("phone Find in PhoneTerminal", () => {
  it("is closed until the dock asks for it, then opens above the dock with the field focused", () => {
    mount();
    expect(q("kb-term-phone-findbar")).toBeNull();
    click("probe-open-find");
    const bar = q("kb-term-phone-findbar")!;
    expect(bar).not.toBeNull();
    expect(document.activeElement).toBe(q("kb-term-phone-find-input"));
    // Above the dock: the bar precedes the dock's wrapper in document order.
    expect(bar.compareDocumentPosition(q("probe-open-find")!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("counts, steps and selects in the terminal, and never sends input", () => {
    const m = mount();
    click("probe-open-find");
    type("two");
    expect(q("kb-term-phone-find-note")!.textContent).toBe("2 matches");
    click("kb-term-phone-find-next");
    expect(q("kb-term-phone-find-note")!.textContent).toBe("1/2");
    expect(m.select).toHaveBeenLastCalledWith(4, 0, 3);
    click("kb-term-phone-find-next");
    expect(m.select).toHaveBeenLastCalledWith(0, 1, 3);
    expect(m.send).not.toHaveBeenCalled();
  });

  it("Escape and Close close it; without direct typing nothing takes focus afterwards", () => {
    mount();
    click("probe-open-find");
    act(() => {
      q("kb-term-phone-find-input")!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(q("kb-term-phone-findbar")).toBeNull();
    expect(host!.querySelector("[data-kb-term-input]")).toBeNull();
    expect(document.activeElement?.tagName).toBe("BODY");
    click("probe-open-find");
    click("kb-term-phone-find-close");
    expect(q("kb-term-phone-findbar")).toBeNull();
  });

  it("with direct typing on, closing hands focus back to the proxy", () => {
    act(() => setPhoneDirectPref(true));
    mount();
    const proxy = host!.querySelector("[data-kb-term-input]") as HTMLElement;
    expect(proxy).not.toBeNull();
    click("probe-open-find");
    expect(document.activeElement).toBe(q("kb-term-phone-find-input"));
    click("kb-term-phone-find-close");
    expect(document.activeElement).toBe(proxy);
  });

  it("Find is Watch-only: Read has no entry, and switching to Read closes an open bar", () => {
    mount();
    click("probe-open-find");
    expect(q("kb-term-phone-findbar")).not.toBeNull();
    act(() => setModeOuter("read"));
    expect(q("kb-term-phone-findbar")).toBeNull();
    expect(q("probe-open-find")).toBeNull();
    expect(q("probe-no-find")).not.toBeNull();
  });
});
