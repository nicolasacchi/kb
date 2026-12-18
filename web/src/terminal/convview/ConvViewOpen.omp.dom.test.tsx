// @vitest-environment jsdom
// OMP-CONV - the desktop panel hook opens the Conversation view on a long upward scroll for
// omp (capability convAutoOpen), as it does for claude, and attaches nothing for a harness
// without the capability. Real hook, fake xterm, mocked eligibility read.

import { act, createElement, useRef, type MutableRefObject } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FakeTerm } from "./fakeTerm.testkit";
import { TermRailContext } from "../rail/context";
import { resetPrefsSnapshotForTests } from "./convViewPrefs";
import { useConvViewPanel, type ConvCloseWhy, type PanelTerm } from "./useConvViewPanel";

const conv = vi.hoisted(() => ({ sids: [] as Array<string | undefined> }));
// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useConversation", () => ({
  useConversation: (sid: string | undefined) => {
    conv.sids.push(sid);
    return { data: { kind: "ok", kb: "k", conversation: { capture_gen: "1000-5" } }, isError: false, isFetching: false, isFetched: true };
  },
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const ROWS = 30;
const CELL = 17;

function rect(top: number, height: number): DOMRect {
  return { top, height, bottom: top + height, left: 0, right: 800, width: 800, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
}

class PanelFake extends FakeTerm implements PanelTerm {
  focus(): void {}
  onCursorMove(): { dispose(): void } {
    return { dispose() {} };
  }
  onResize(): { dispose(): void } {
    return { dispose() {} };
  }
}

interface Dom {
  shell: HTMLElement;
  chrome: HTMLElement;
  pane: HTMLElement;
  host: HTMLElement;
  term: PanelFake;
}

function buildDom(): Dom {
  const shell = document.createElement("section");
  shell.className = "kb-termshell";
  shell.innerHTML = `<div class="kb-term"><div class="kb-term__bar"></div><div class="pane"><div class="host"><div class="xterm"><div class="xterm-screen"></div></div></div></div></div>`;
  document.body.append(shell);
  const pane = shell.querySelector<HTMLElement>(".pane")!;
  const host = shell.querySelector<HTMLElement>(".host")!;
  pane.getBoundingClientRect = () => rect(0, 600);
  host.querySelector<HTMLElement>(".xterm-screen")!.getBoundingClientRect = () => rect(0, ROWS * CELL);
  const term = new PanelFake(ROWS, 100, host.querySelector<HTMLElement>(".xterm")!);
  term.promptBox(1);
  return { shell, chrome: shell.querySelector<HTMLElement>(".kb-term__bar")!, pane, host, term };
}

function Panel(p: { dom: Dom; harness: string }) {
  const openRef = useRef(false);
  const closeRef = useRef<(why: ConvCloseWhy) => void>(() => undefined);
  const termRef = useRef<PanelTerm | null>(p.dom.term);
  const hostRef = useRef<HTMLElement | null>(p.dom.host);
  const paneRef = useRef<HTMLElement | null>(p.dom.pane);
  const panel = useConvViewPanel({
    termRef,
    hostRef,
    paneRef,
    panelEl: p.dom.pane,
    termInst: p.dom.term,
    isMobile: false,
    harness: p.harness,
    termId: "t1",
    gridRows: ROWS,
    liveRows: [],
    setStatus: () => undefined,
    openRef: openRef as MutableRefObject<boolean>,
    closeRef,
  });
  return createElement("div", { "data-testid": "state" }, panel.view ? "open" : "closed");
}

let root: Root | null = null;
let dom: Dom;

function mount(harness: string): void {
  dom = buildDom();
  const host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  act(() =>
    root!.render(
      createElement(TermRailContext.Provider, { value: { termId: "t1", harness, sid: "s1" } }, createElement(Panel, { dom, harness })),
    ),
  );
}
const state = (): string => document.querySelector('[data-testid="state"]')?.textContent ?? "";

/** A deliberate long upward scroll: a wheel over the shell, then the lines. */
function scrollUp(): void {
  act(() => {
    dom.chrome.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, bubbles: true, cancelable: true }));
  });
  act(() => dom.term.scrollLines(-12));
}

beforeEach(() => {
  conv.sids = [];
  (globalThis as { ResizeObserver?: unknown }).ResizeObserver = class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  };
  window.localStorage.clear();
  resetPrefsSnapshotForTests();
});
afterEach(() => {
  act(() => root?.unmount());
  root = null;
  window.localStorage.clear();
  resetPrefsSnapshotForTests();
  document.body.innerHTML = "";
});

describe("the desktop panel opens the Conversation view by capability", () => {
  it.each(["omp", "claude"])("%s: a long upward scroll opens it, and the read starts", async (h) => {
    mount(h);
    expect(state()).toBe("closed");
    scrollUp();
    await act(async () => {
      await Promise.resolve();
    });
    expect(state()).toBe("open");
    expect(conv.sids).toContain("s1");
  });

  it("codex: no wheel probe, no read, nothing opens", async () => {
    mount("codex");
    scrollUp();
    await act(async () => {
      await Promise.resolve();
    });
    expect(state()).toBe("closed");
    expect(conv.sids.every((s) => s === undefined)).toBe(true);
  });
});
