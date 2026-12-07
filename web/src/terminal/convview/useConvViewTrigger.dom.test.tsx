// @vitest-environment jsdom
// CVTRIG - the trigger's arming, opening, hysteresis and undo rules against a
// fake xterm (real xterm onScroll sequencing is the CVVIEW e2e's job), plus one
// composition case through SCROLLPIN's real wheel router.

import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { registerWheelPanel } from "../termWheel";
import type { ConvGates } from "./convTerm";
import { FakeTerm } from "./fakeTerm.testkit";
import { attachConvViewPin } from "./useConvViewPin";
import {
  attachConvViewTrigger,
  openThreshold,
  useConvViewTrigger,
  type ConvRefuseWhy,
  type ConvTriggerOptions,
  type ConvViewTrigger,
} from "./useConvViewTrigger";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface Rig {
  shell: HTMLElement;
  chrome: HTMLElement;
  xterm: HTMLElement;
  textarea: HTMLTextAreaElement;
  outside: HTMLElement;
  term: FakeTerm;
  clock: { t: number };
  opened: number;
  undone: number;
  gates: ConvGates;
  trigger: ConvViewTrigger;
}

const OK: ConvGates = { raw: false, ineligible: false, blocked: false, stale: false, harnessOk: true };
let rigs: Rig[] = [];

function rig(o: { rows?: number; baseY?: number; opts?: Partial<ConvTriggerOptions> } = {}): Rig {
  const shell = document.createElement("section");
  shell.className = "kb-termshell";
  shell.innerHTML = `<div class="kb-term"><div class="kb-term__bar"></div><div class="xterm"><textarea></textarea></div></div>`;
  const outside = document.createElement("div");
  document.body.append(shell, outside);
  const xterm = shell.querySelector<HTMLElement>(".xterm")!;
  const term = new FakeTerm(o.rows ?? 24, o.baseY ?? 200, xterm);
  const r: Rig = {
    shell,
    chrome: shell.querySelector<HTMLElement>(".kb-term__bar")!,
    xterm,
    textarea: shell.querySelector("textarea")!,
    outside,
    term,
    clock: { t: 0 },
    opened: 0,
    undone: 0,
    gates: { ...OK },
    trigger: null as unknown as ConvViewTrigger, // assigned just below
  };
  r.trigger = attachConvViewTrigger({
    termRef: { current: term },
    scopeEl: shell,
    enabled: true,
    now: () => r.clock.t,
    gates: () => r.gates,
    onOpen: () => void (r.opened += 1),
    onUndo: () => void (r.undone += 1),
    ...o.opts,
  });
  rigs.push(r);
  return r;
}

afterEach(() => {
  for (const r of rigs) r.trigger.dispose();
  rigs = [];
  document.body.innerHTML = "";
});

function wheel(target: Element, deltaY: number, init: WheelEventInit = {}): void {
  target.dispatchEvent(new WheelEvent("wheel", { deltaY, bubbles: true, cancelable: true, ...init }));
}
function key(target: Element, k: string, init: KeyboardEventInit = {}): void {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init }));
}
function pointerDown(target: Element): void {
  target.dispatchEvent(new Event("pointerdown", { bubbles: true, cancelable: true }));
}
function pointerUp(target: Element): void {
  target.dispatchEvent(new Event("pointerup", { bubbles: true, cancelable: true }));
}

describe("openThreshold", () => {
  it("is max(8, ceil(rows/4))", () => {
    expect(openThreshold(24)).toBe(8);
    expect(openThreshold(40)).toBe(10);
    expect(openThreshold(100)).toBe(25);
  });
});

describe("arming and opening", () => {
  it("one notch (< K) does not open; a long wheel does, once", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.term.scrollLines(-3);
    expect(r.opened).toBe(0);
    r.clock.t = 50;
    wheel(r.chrome, -100);
    r.term.scrollLines(-5); // 8 lines in total: y = base - 8
    expect(r.opened).toBe(1);
    r.term.scrollLines(-5);
    expect(r.opened).toBe(1);
  });

  it("opens when SCROLLPIN's listener already routed the wheel before ours ran", () => {
    const r = rig();
    r.term.scrollLines(-12); // onScroll first, no intent yet
    expect(r.opened).toBe(0);
    wheel(r.chrome, -100);
    expect(r.opened).toBe(1);
  });

  it("a stale unarmed scroll (older than the window) does not count", () => {
    const r = rig();
    r.term.scrollLines(-12);
    r.clock.t = 1000;
    wheel(r.chrome, -100);
    expect(r.opened).toBe(0);
  });

  it("wheel down, deltaY 0 and ctrl-wheel never arm", () => {
    const r = rig();
    wheel(r.chrome, 100);
    wheel(r.chrome, 0);
    wheel(r.chrome, -100, { ctrlKey: true });
    expect(r.trigger.armed).toBe(false);
    r.term.scrollLines(-12);
    expect(r.opened).toBe(0);
  });

  it("Shift+PageUp arms; plain PageUp and Shift+other keys never do", () => {
    for (const [k, init] of [
      ["PageUp", {}],
      ["ArrowUp", { shiftKey: true }],
      ["PageUp", { shiftKey: true, ctrlKey: true }],
    ] as const) {
      const r = rig();
      key(r.textarea, k, init);
      r.term.scrollLines(-12);
      expect(r.opened).toBe(0);
    }
    const r = rig();
    key(r.textarea, "PageUp", { shiftKey: true });
    r.term.scrollLines(-23);
    expect(r.opened).toBe(1);
  });

  it("the intent window is 400 ms", () => {
    const a = rig();
    wheel(a.chrome, -100);
    a.clock.t = 399;
    a.term.scrollLines(-12);
    expect(a.opened).toBe(1);

    const b = rig();
    wheel(b.chrome, -100);
    b.clock.t = 401;
    b.term.scrollLines(-12);
    expect(b.opened).toBe(0);
  });

  it("does not open when baseY < K", () => {
    const r = rig({ baseY: 7 });
    wheel(r.chrome, -100);
    r.term.scrollLines(-7);
    expect(r.opened).toBe(0);
  });

  it("does not open on the alternate buffer", () => {
    const r = rig();
    r.term.type = "alternate";
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(r.opened).toBe(0);
  });

  it("ignores scrolls made inside noteProgrammatic", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.trigger.noteProgrammatic(() => r.term.scrollLines(-12));
    expect(r.opened).toBe(0);
  });

  it("output while scrolled up (onScroll with an unchanged viewportY) never opens", () => {
    const r = rig();
    r.term.scrollLines(-7); // below K, unarmed
    r.clock.t = 1000;
    wheel(r.chrome, -100);
    r.term.output(2); // baseY - viewportY is now 9 >= K, but viewportY did not decrease
    r.term.output(2);
    expect(r.opened).toBe(0);
  });

  it("pointerdown inside the xterm element then onScroll arms; onScroll alone never does", () => {
    const a = rig();
    a.term.scrollLines(-12);
    expect(a.opened).toBe(0);

    const b = rig();
    pointerDown(b.xterm);
    b.term.scrollLines(-12);
    expect(b.opened).toBe(1);

    const c = rig();
    pointerDown(c.chrome); // not inside the xterm element
    c.term.scrollLines(-12);
    expect(c.opened).toBe(0);
  });

  it("a pointerdown's arm lapses after the window", () => {
    const r = rig();
    pointerDown(r.xterm);
    pointerUp(r.xterm);
    r.clock.t = 500;
    r.term.scrollLines(-12);
    expect(r.opened).toBe(0);
  });

  it("a held scrollbar drag stays armed past 400 ms", () => {
    const r = rig();
    pointerDown(r.xterm);
    r.clock.t = 900;
    r.term.scrollLines(-12);
    expect(r.opened).toBe(1);
  });

  it("a wheel inside the shell scope arms, even over the chrome; outside it does not", () => {
    const a = rig();
    wheel(a.outside, -100);
    expect(a.trigger.armed).toBe(false);
    a.term.scrollLines(-12);
    expect(a.opened).toBe(0);

    const b = rig();
    wheel(b.chrome, -100);
    expect(b.trigger.armed).toBe(true);
    b.term.scrollLines(-12);
    expect(b.opened).toBe(1);

    const c = rig();
    wheel(c.xterm, -100);
    expect(c.trigger.armed).toBe(true);
  });

  it("armed reflects the 400 ms window", () => {
    const r = rig();
    wheel(r.chrome, -100);
    expect(r.trigger.armed).toBe(true);
    r.clock.t = 401;
    expect(r.trigger.armed).toBe(false);
  });

  it("never calls preventDefault on the wheel", () => {
    const r = rig();
    const e = new WheelEvent("wheel", { deltaY: -100, bubbles: true, cancelable: true });
    r.chrome.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(false);
  });
});

describe("gates", () => {
  it.each([
    ["raw", { raw: true }],
    ["ineligible", { ineligible: true }],
    ["blocked", { blocked: true }],
    ["stale", { stale: true }],
    ["harnessOk=false", { harnessOk: false }],
  ] as const)("%s blocks auto-open", (_n, g) => {
    const r = rig();
    r.gates = { ...OK, ...g };
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(r.opened).toBe(0);
  });

  it("is read at decision time", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.gates = { ...OK, raw: true };
    r.term.scrollLines(-9);
    expect(r.opened).toBe(0);
    r.gates = { ...OK };
    r.term.scrollLines(-1);
    expect(r.opened).toBe(1);
  });
});

describe("hysteresis", () => {
  function reopenAttempt(r: Rig): void {
    r.clock.t += 1000;
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
  }

  it("after a close there is no auto-reopen until the bottom is observed once", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(r.opened).toBe(1);
    r.trigger.noteClosed();
    r.trigger.noteProgrammatic(() => r.term.scrollToBottom()); // our own pin does not count
    reopenAttempt(r);
    expect(r.opened).toBe(1);
    r.trigger.noteAtBottom();
    r.trigger.noteProgrammatic(() => r.term.scrollToBottom());
    reopenAttempt(r);
    expect(r.opened).toBe(2);
  });

  it("a user scroll that reaches the bottom (a Raw scrollback peek) satisfies it", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    r.trigger.noteClosed();
    r.trigger.noteProgrammatic(() => r.term.scrollToBottom());
    r.gates = { ...OK, raw: true };
    reopenAttempt(r); // the peek: scrolled up in Raw, no open
    expect(r.opened).toBe(1);
    r.clock.t += 1000;
    r.term.scrollLines(+50); // back to the bottom by hand
    r.gates = { ...OK };
    reopenAttempt(r);
    expect(r.opened).toBe(2);
  });

  it("does not open again while it is still open", () => {
    const r = rig();
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    r.clock.t += 100;
    wheel(r.chrome, -100);
    r.term.scrollLines(-5);
    expect(r.opened).toBe(1);
  });
});

describe("accidental-open undo", () => {
  function opened(): Rig {
    const r = rig();
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(r.opened).toBe(1);
    return r;
  }

  it("a wheel down at 1.4 s closes; at 1.6 s does not", () => {
    const a = opened();
    a.clock.t = 1400;
    wheel(a.chrome, 100);
    expect(a.undone).toBe(1);

    const b = opened();
    b.clock.t = 1600;
    wheel(b.chrome, 100);
    expect(b.undone).toBe(0);
  });

  it("fires once", () => {
    const r = opened();
    r.clock.t = 1000;
    wheel(r.chrome, 100);
    wheel(r.chrome, 100);
    expect(r.undone).toBe(1);
  });

  it("the rest of the opening gesture does not cancel it, a later wheel up does", () => {
    const a = rig();
    wheel(a.chrome, -100);
    a.term.scrollLines(-12);
    a.clock.t = 100;
    wheel(a.chrome, -100); // same gesture, still inside the window
    a.clock.t = 1000;
    wheel(a.chrome, 100);
    expect(a.undone).toBe(1);

    const b = opened();
    b.clock.t = 800;
    wheel(b.chrome, -100); // a new gesture: other interaction
    b.clock.t = 1000;
    wheel(b.chrome, 100);
    expect(b.undone).toBe(0);
  });

  it("a key or pointer press since the open cancels it", () => {
    const a = opened();
    a.clock.t = 800;
    key(a.textarea, "a");
    a.clock.t = 1000;
    wheel(a.chrome, 100);
    expect(a.undone).toBe(0);

    const b = opened();
    b.clock.t = 800;
    pointerDown(b.xterm);
    b.clock.t = 1000;
    wheel(b.chrome, 100);
    expect(b.undone).toBe(0);
  });

  it("is not offered when the view was not opened by the trigger", () => {
    const r = rig();
    wheel(r.chrome, 100);
    expect(r.undone).toBe(0);
  });

  it("openedAtMs records the auto-open time", () => {
    const r = rig();
    expect(r.trigger.openedAtMs).toBeNull();
    r.clock.t = 50;
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(r.trigger.openedAtMs).toBe(50);
  });
});

describe("with the pin", () => {
  it("our own re-pin is invisible: no re-arm, no second open", async () => {
    const r = rig();
    attachConvViewPin(r.term, r.trigger.noteProgrammatic);
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    await Promise.resolve();
    expect(r.term.viewportY).toBe(r.term.baseY);
    expect(r.opened).toBe(1);
    expect(r.trigger.armed).toBe(true); // the wheel's own window, not ours
    r.trigger.noteClosed();
    r.clock.t = 1000;
    expect(r.trigger.armed).toBe(false);
  });
});

describe("composition with SCROLLPIN's real wheel router", () => {
  function compose(order: "panel-first" | "trigger-first"): { r: Rig; off: () => void } {
    const r = rig(); // the trigger is attached first (its document listener is registered first)
    const el = r.shell.querySelector<HTMLElement>(".kb-term")!;
    const w = { rows: r.term.rows, element: r.xterm, scrollLines: (n: number) => r.term.scrollLines(n) };
    if (order === "trigger-first") return { r, off: registerWheelPanel({ el, scope: r.shell, term: () => w }) };
    r.trigger.dispose();
    const off = registerWheelPanel({ el, scope: r.shell, term: () => w });
    r.trigger = attachConvViewTrigger({
      termRef: { current: r.term },
      scopeEl: r.shell,
      enabled: true,
      now: () => r.clock.t,
      gates: () => r.gates,
      onOpen: () => void (r.opened += 1),
    });
    return { r, off };
  }

  it.each(["panel-first", "trigger-first"] as const)("wheel over chrome -> routeWheel -> scrollLines -> opens (%s)", (order) => {
    const { r, off } = compose(order);
    try {
      wheel(r.chrome, -400); // 400 px at the 16 px fallback cell = 25 lines, capped at 24 rows
      expect(r.term.scrollLinesCalls).toEqual([-24]);
      expect(r.opened).toBe(1);
    } finally {
      off();
    }
  });

  it("a wheel over the chrome below one K does not open", () => {
    const { r, off } = compose("panel-first");
    try {
      wheel(r.chrome, -48); // 3 lines
      expect(r.term.scrollLinesCalls).toEqual([-3]);
      expect(r.opened).toBe(0);
    } finally {
      off();
    }
  });
});

describe("lazily created terminal (termRef null at attach)", () => {
  function lazy() {
    const shell = document.createElement("section");
    shell.innerHTML = `<div class="bar"></div><div class="xterm"><textarea></textarea></div>`;
    document.body.append(shell);
    const xterm = shell.querySelector<HTMLElement>(".xterm")!;
    const termRef: { current: FakeTerm | null } = { current: null };
    const clock = { t: 0 };
    const o = { opened: 0 };
    const trigger = attachConvViewTrigger({
      termRef,
      scopeEl: shell,
      enabled: true,
      now: () => clock.t,
      onOpen: () => void (o.opened += 1),
    });
    rigs.push({ trigger } as unknown as Rig);
    const term = new FakeTerm(24, 200, xterm);
    return { shell, xterm, termRef, term, o };
  }

  it("pointerdown then onScroll arms once the term appears", () => {
    const l = lazy();
    l.termRef.current = l.term;
    pointerDown(l.xterm);
    l.term.scrollLines(-12);
    expect(l.o.opened).toBe(1);
  });

  it("Shift+PageUp arms once the term appears", () => {
    const l = lazy();
    l.termRef.current = l.term;
    key(l.xterm.querySelector("textarea")!, "PageUp", { shiftKey: true });
    l.term.scrollLines(-12);
    expect(l.o.opened).toBe(1);
  });

  it("the first wheel binds and arms", () => {
    const l = lazy();
    l.termRef.current = l.term;
    wheel(l.shell.querySelector(".bar")!, -100);
    l.term.scrollLines(-12);
    expect(l.o.opened).toBe(1);
  });
});

describe("onOpen declining", () => {
  it("returning false releases the latch so a later gesture can open", () => {
    const r = rig();
    let n = 0;
    r.trigger.dispose();
    r.trigger = attachConvViewTrigger({
      termRef: { current: r.term },
      scopeEl: r.shell,
      enabled: true,
      now: () => r.clock.t,
      onOpen: () => {
        n += 1;
        return n > 1;
      },
    });
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    expect(n).toBe(1);
    r.clock.t = 1000;
    wheel(r.chrome, -100);
    r.term.scrollLines(-2);
    expect(n).toBe(2);
  });
});

describe("useConvViewTrigger hook", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
  });

  it("binds on mount, opens, and unbinds on unmount", () => {
    const shell = document.createElement("section");
    shell.innerHTML = `<div class="bar"></div><div class="xterm"></div>`;
    document.body.append(shell);
    const term = new FakeTerm(24, 200, shell.querySelector<HTMLElement>(".xterm")!);
    const clock = { t: 0 };
    let opened = 0;
    const box: { api: ConvViewTrigger | null } = { api: null };
    const termRef = { current: term };
    function Probe(): null {
      box.api = useConvViewTrigger({ termRef, scopeEl: shell, enabled: true, now: () => clock.t, onOpen: () => void (opened += 1) });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe)));
    wheel(shell.querySelector(".bar")!, -100);
    expect(box.api!.armed).toBe(true);
    term.scrollLines(-12);
    expect(opened).toBe(1);
    act(() => root.unmount());
    expect(term.listeners.size).toBe(0);
    wheel(shell.querySelector(".bar")!, -100);
    term.scrollLines(-12);
    expect(opened).toBe(1);
  });

  it("an inline now arrow does not reset the hysteresis across re-renders", () => {
    const shell = document.createElement("section");
    shell.innerHTML = `<div class="bar"></div><div class="xterm"></div>`;
    document.body.append(shell);
    const term = new FakeTerm(24, 200, shell.querySelector<HTMLElement>(".xterm")!);
    const clock = { t: 0 };
    let opened = 0;
    const box: { api: ConvViewTrigger | null } = { api: null };
    const termRef = { current: term };
    function Probe(): null {
      box.api = useConvViewTrigger({ termRef, scopeEl: shell, enabled: true, now: () => clock.t, onOpen: () => void (opened += 1) });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe)));
    wheel(shell.querySelector(".bar")!, -100);
    term.scrollLines(-12);
    expect(opened).toBe(1);
    box.api!.noteClosed();
    act(() => root.render(createElement(Probe))); // new inline arrow identity
    clock.t = 1000;
    wheel(shell.querySelector(".bar")!, -100);
    term.scrollLines(-12);
    expect(opened).toBe(1); // still no reopen until the bottom
    act(() => root.unmount());
  });

  it("enabled=false attaches nothing", () => {
    const shell = document.createElement("section");
    document.body.append(shell);
    const term = new FakeTerm(24, 200, shell);
    const box: { api: ConvViewTrigger | null } = { api: null };
    function Probe(): null {
      box.api = useConvViewTrigger({ termRef: { current: term }, scopeEl: shell, enabled: false, onOpen: () => {} });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe)));
    expect(term.listeners.size).toBe(0);
    expect(box.api!.armed).toBe(false);
    act(() => root.unmount());
  });
});

describe("arm() (a gesture the trigger cannot observe)", () => {
  it("baselines at the current viewportY, and a later drop past K opens", () => {
    const r = rig();
    r.term.scrollLines(-3); // before the arm: not part of the intent
    r.trigger.arm();
    expect(r.trigger.armed).toBe(true);
    r.term.scrollLines(-5); // 5 below the baseline, 8 below the base: opens at K = 8
    expect(r.opened).toBe(1);
  });

  it("an onScroll that never decreased since the arm does not open", () => {
    const r = rig();
    r.term.scrollLines(-12); // unarmed
    r.trigger.arm();
    r.term.output(1); // output while scrolled up fires onScroll with no decrease
    expect(r.opened).toBe(0);
  });

  it("a lapsed intent window does not open", () => {
    const r = rig();
    r.trigger.arm();
    r.clock.t = 1000;
    r.term.scrollLines(-12);
    expect(r.opened).toBe(0);
  });

  it("picks up a lazily created terminal (the first arm binds)", () => {
    const shell = document.createElement("section");
    document.body.append(shell);
    const termRef: { current: FakeTerm | null } = { current: null };
    let opened = 0;
    const t = attachConvViewTrigger({ termRef, scopeEl: shell, enabled: true, now: () => 0, onOpen: () => void (opened += 1) });
    const term = new FakeTerm(24, 200, shell);
    termRef.current = term;
    t.arm();
    term.scrollLines(-9);
    expect(opened).toBe(1);
    t.dispose();
  });

  it("the React wrapper forwards arm and is a no-op while disabled", () => {
    const shell = document.createElement("section");
    document.body.append(shell);
    const term = new FakeTerm(24, 200, shell);
    let opened = 0;
    const box: { api: ConvViewTrigger | null } = { api: null };
    function Probe(p: { enabled: boolean }): null {
      box.api = useConvViewTrigger({ termRef: { current: term }, scopeEl: shell, enabled: p.enabled, now: () => 0, onOpen: () => void (opened += 1) });
      return null;
    }
    const root = createRoot(document.createElement("div"));
    act(() => root.render(createElement(Probe, { enabled: false })));
    box.api!.arm();
    term.scrollLines(-12);
    expect(opened).toBe(0);
    act(() => root.render(createElement(Probe, { enabled: true })));
    box.api!.arm();
    term.scrollLines(-12);
    expect(opened).toBe(1);
    act(() => root.unmount());
  });
});

describe("CVMIN resume after the lazy eligibility answer", () => {
  /** A long wheel-up gesture while the eligibility read has not answered. */
  function coldGesture(r: Rig): void {
    r.gates = { ...OK, ineligible: true };
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    wheel(r.chrome, -100); // the gesture continues: a SECOND wheel event makes it deferrable
    expect(r.opened).toBe(0);
  }

  it("declines while ineligible, then opens once on resume() when the answer lands", () => {
    const r = rig();
    coldGesture(r);
    r.clock.t = 1200; // the 400 ms intent window is long gone
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(1);
    r.trigger.resume();
    expect(r.opened).toBe(1);
  });

  it("resume() with no refused gesture does nothing", () => {
    const r = rig();
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("is bounded: 3001 ms after the refusal it does not open; 3000 does", () => {
    const a = rig();
    coldGesture(a);
    a.clock.t = 3001;
    a.gates = { ...OK };
    a.trigger.resume();
    expect(a.opened).toBe(0);

    const b = rig();
    coldGesture(b);
    b.clock.t = 3000;
    b.gates = { ...OK };
    b.trigger.resume();
    expect(b.opened).toBe(1);
  });

  it("a keydown inside the xterm in between cancels it", () => {
    const r = rig();
    coldGesture(r);
    key(r.textarea, "a");
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("a pointerdown inside the xterm in between cancels it", () => {
    const r = rig();
    coldGesture(r);
    pointerDown(r.xterm);
    pointerUp(r.xterm);
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("returning to the bottom in between cancels it", () => {
    const r = rig();
    coldGesture(r);
    r.term.scrollLines(12);
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("a viewport that is no longer K rows up does not open", () => {
    const r = rig();
    coldGesture(r);
    r.trigger.noteProgrammatic(() => r.term.scrollLines(10)); // 2 rows up, invisible to the trigger
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("any other refusing gate keeps it closed (blocked, raw)", () => {
    for (const other of [{ blocked: true }, { raw: true }] as const) {
      const r = rig();
      coldGesture(r);
      r.gates = { ...OK, ...other };
      r.trigger.resume();
      expect(r.opened).toBe(0);
    }
  });

  it("a refusal for another gate is never deferred", () => {
    const r = rig();
    r.gates = { ...OK, ineligible: true, blocked: true };
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    wheel(r.chrome, -100);
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("noteClosed clears the deferral", () => {
    const r = rig();
    coldGesture(r);
    r.trigger.noteClosed();
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("an onOpen that declines (false) releases the latch", () => {
    const r = rig();
    let calls = 0;
    r.trigger.dispose();
    r.trigger = attachConvViewTrigger({
      termRef: { current: r.term },
      scopeEl: r.shell,
      enabled: true,
      now: () => r.clock.t,
      gates: () => r.gates,
      onOpen: () => {
        calls += 1;
        return false;
      },
    });
    coldGesture(r);
    r.gates = { ...OK };
    r.trigger.resume();
    expect(calls).toBe(1);
    r.trigger.resume();
    expect(calls).toBe(1); // consumed, not retried
  });

  it("a single notch that moves K rows is refused and never resumed", () => {
    const r = rig();
    r.gates = { ...OK, ineligible: true };
    wheel(r.chrome, -30);
    r.term.scrollLines(-12);
    r.clock.t = 500;
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("scroll events after a keydown cannot re-arm the deferral", () => {
    const r = rig();
    r.gates = { ...OK, ineligible: true };
    wheel(r.chrome, -100);
    r.term.scrollLines(-6);
    wheel(r.chrome, -100);
    key(r.textarea, "a");
    r.term.scrollLines(-6); // still inside the old 400 ms window, viewport K rows up
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });

  it("the 3 s bound runs from the start of the intent, not the last refusal", () => {
    const r = rig();
    r.gates = { ...OK, ineligible: true };
    wheel(r.chrome, -100);
    r.term.scrollLines(-6);
    for (let i = 1; i <= 12; i += 1) {
      r.clock.t = i * 300; // a continuous gesture, each event inside the window
      wheel(r.chrome, -100);
      r.term.scrollLines(-1);
    }
    r.gates = { ...OK };
    r.trigger.resume();
    expect(r.opened).toBe(0);
  });
});

describe("CVPHONE2 deferral bound counted for a slow read", () => {
  function cold(r: Rig): void {
    r.gates = { ...OK, ineligible: true };
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    wheel(r.chrome, -100);
    expect(r.opened).toBe(0);
  }

  it("deferFrom answer: an answer 4 s after the intent opens, 11 s does not (cap 10 s), the default stays 3 s", () => {
    const slow = rig({ opts: { deferFrom: "answer" } });
    cold(slow);
    slow.clock.t = 4000;
    slow.gates = { ...OK };
    slow.trigger.resume();
    expect(slow.opened).toBe(1);

    const late = rig({ opts: { deferFrom: "answer" } });
    cold(late);
    late.clock.t = 11_000;
    late.gates = { ...OK };
    late.trigger.resume();
    expect(late.opened).toBe(0);

    const desktop = rig();
    cold(desktop);
    desktop.clock.t = 4000;
    desktop.gates = { ...OK };
    desktop.trigger.resume();
    expect(desktop.opened).toBe(0);
  });

  it("the cap is configurable and inclusive", () => {
    const a = rig({ opts: { deferFrom: "answer", deferCapMs: 6000 } });
    cold(a);
    a.clock.t = 6000;
    a.gates = { ...OK };
    a.trigger.resume();
    expect(a.opened).toBe(1);
    const b = rig({ opts: { deferFrom: "answer", deferCapMs: 6000 } });
    cold(b);
    b.clock.t = 6001;
    b.gates = { ...OK };
    b.trigger.resume();
    expect(b.opened).toBe(0);
  });

  it("every cancel rule still holds in answer mode (a key, a new pointerdown, back at the bottom)", () => {
    const k = rig({ opts: { deferFrom: "answer" } });
    cold(k);
    key(k.textarea, "a");
    k.gates = { ...OK };
    k.trigger.resume();
    expect(k.opened).toBe(0);

    const p = rig({ opts: { deferFrom: "answer" } });
    cold(p);
    pointerDown(p.xterm);
    pointerUp(p.xterm);
    p.gates = { ...OK };
    p.trigger.resume();
    expect(p.opened).toBe(0);

    const b = rig({ opts: { deferFrom: "answer" } });
    cold(b);
    b.term.scrollLines(12);
    b.gates = { ...OK };
    b.trigger.resume();
    expect(b.opened).toBe(0);
  });
});

describe("CVPHONE2 onRefuse", () => {
  function drag(r: Rig): void {
    wheel(r.chrome, -100);
    r.term.scrollLines(-12);
    wheel(r.chrome, -100);
  }
  function refusals(g: Partial<ConvGates>, short = false): ConvRefuseWhy[] {
    const seen: ConvRefuseWhy[] = [];
    const r = rig({ opts: { onRefuse: (w) => void seen.push(w) } });
    r.gates = { ...OK, ...g };
    if (short) {
      wheel(r.chrome, -100);
      r.term.scrollLines(-2);
      wheel(r.chrome, -100);
    } else drag(r);
    return seen;
  }

  it("names the refusing gate of a drag that passed K", () => {
    expect(refusals({ blocked: true })).toContain("blocked");
    expect(refusals({ ineligible: true })).toContain("ineligible");
    expect(refusals({ stale: true })).toContain("stale");
    expect(refusals({ raw: true })).toContain("raw");
  });
  it("is silent for a drag shorter than K, a non-claude harness and an allowed drag", () => {
    expect(refusals({ blocked: true }, true)).toEqual([]);
    expect(refusals({ harnessOk: false, blocked: true })).toEqual([]);
    expect(refusals({})).toEqual([]);
  });
});
