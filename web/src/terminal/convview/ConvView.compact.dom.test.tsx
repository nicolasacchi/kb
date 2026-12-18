// @vitest-environment jsdom
// CVPHONE2 - the phone's compact mode, the strip divider and the no-blur mousedown guard. The list is
// stubbed; everything else of ConvView is real. jsdom has no layout, so the real scroller height at the
// minimum box is the e2e's job; here the arithmetic behind that minimum is pinned.

import { cleanup, fireEvent, render } from "@testing-library/react";
import { forwardRef, useImperativeHandle, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  CONV_COMPACT_BAR_PX,
  CONV_COMPACT_BELOW_PX,
  CONV_COMPACT_LIST_PAD_PX,
  CONV_COMPACT_MIN_PX,
  CONV_LINE_PX,
} from "./convState";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(_props: { onAtEnd(a: boolean): void }, ref): ReactElement {
    useImperativeHandle(ref, () => ({
      jumpTo: () => false,
      scrollToEnd: () => undefined,
      scrollByPx: () => undefined,
      isAtEnd: () => true,
      scroller: () => null,
    }));
    return <div data-testid="convview-scroll" className="kb-convview__scroll">some turn text</div>;
  }),
}));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: undefined,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    total: 0,
    loadedFrom: undefined,
    loadOlder: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({
  useSessionFiles: () => ({ data: [] }),
  useSessionCommits: () => ({ data: [] }),
}));

import { ConvView } from "./ConvView";

function mount(over: { height?: number; phone?: boolean } = {}) {
  return render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness="claude"
      termId="t1"
      rows={30}
      stripRows={8}
      onStripRows={() => undefined}
      onClose={() => undefined}
      height={over.height ?? 300}
      cellPx={17}
      maxStripRows={20}
      onRawScrollback={() => undefined}
      onFocusTerm={() => undefined}
      {...(over.phone ? { phone: true } : {})}
    />,
  );
}

afterEach(cleanup);

describe("the compact constants", () => {
  it("the minimum compact view leaves the list two lines after the bar and the list padding", () => {
    expect(CONV_COMPACT_MIN_PX - CONV_COMPACT_BAR_PX - CONV_COMPACT_LIST_PAD_PX).toBeGreaterThanOrEqual(2 * CONV_LINE_PX);
    expect(CONV_COMPACT_MIN_PX).toBeLessThan(CONV_COMPACT_BELOW_PX);
  });
});

describe("data-compact", () => {
  it("a phone view under the threshold is compact", () => {
    const { getByTestId } = mount({ phone: true, height: CONV_COMPACT_BELOW_PX - 1 });
    expect(getByTestId("convview").hasAttribute("data-compact")).toBe(true);
  });
  it("a phone view at or over the threshold is not", () => {
    const { getByTestId } = mount({ phone: true, height: CONV_COMPACT_BELOW_PX });
    expect(getByTestId("convview").hasAttribute("data-compact")).toBe(false);
  });
  it("the desktop view (no phone prop) is never compact, whatever its height", () => {
    const { getByTestId } = mount({ height: 130 });
    expect(getByTestId("convview").hasAttribute("data-compact")).toBe(false);
    expect(getByTestId("convview").hasAttribute("data-phone")).toBe(false);
  });
  it("the minimum phone box is compact", () => {
    const { getByTestId } = mount({ phone: true, height: CONV_COMPACT_MIN_PX });
    expect(getByTestId("convview").hasAttribute("data-compact")).toBe(true);
  });
});

describe("the strip divider", () => {
  it("the phone view has none, the desktop view keeps it", () => {
    const phone = mount({ phone: true });
    expect(phone.container.querySelector(".kb-convview__divider")).toBeNull();
    cleanup();
    const desktop = mount();
    expect(desktop.container.querySelector(".kb-convview__divider")).not.toBeNull();
  });
});

describe("the mousedown guard (a tap must not blur the typing proxy)", () => {
  function down(el: Element): boolean {
    // fireEvent returns false when the event was cancelled.
    return fireEvent.mouseDown(el);
  }
  it("plain text on the phone: default prevented", () => {
    const { getByText } = mount({ phone: true });
    expect(down(getByText("some turn text"))).toBe(false);
  });
  it("buttons, inputs and links keep their default", () => {
    const { getByTestId, container } = mount({ phone: true });
    // Back to live prevents focus moves itself (keepFocus); the guard must not double-handle or throw.
    expect(() => down(getByTestId("convview-back"))).not.toThrow();
    const input = container.querySelector("input") as HTMLInputElement;
    expect(down(input)).toBe(true);
    const a = document.createElement("a");
    a.href = "https://example.com/";
    container.querySelector(".kb-convview")!.appendChild(a);
    expect(down(a)).toBe(true);
  });
  it("the desktop view is untouched: text mousedown stays selectable", () => {
    const { getByText } = mount();
    expect(down(getByText("some turn text"))).toBe(true);
  });
  it("a tap on text leaves focus on the element that had it", () => {
    const ta = document.createElement("textarea");
    document.body.appendChild(ta);
    ta.focus();
    const { getByText } = mount({ phone: true });
    down(getByText("some turn text"));
    expect(document.activeElement).toBe(ta);
    ta.remove();
  });
});
