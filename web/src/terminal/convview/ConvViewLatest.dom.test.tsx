// @vitest-environment jsdom
// CVLOOK2 - the Latest pill and the toolbar. The list is stubbed (its measured at-end signal is
// driven by hand); everything else of ConvView is real.

import { cleanup, fireEvent, render } from "@testing-library/react";
import { act, forwardRef, useImperativeHandle, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let reportAtEnd: (atEnd: boolean) => void = () => undefined;
const scrollToEnd = vi.fn();

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(props: { onAtEnd(a: boolean): void }, ref): ReactElement {
    reportAtEnd = props.onAtEnd;
    useImperativeHandle(ref, () => ({
      jumpTo: () => false,
      scrollToEnd,
      scrollByPx: () => undefined,
      isAtEnd: () => true,
    }));
    return <div data-testid="convview-scroll" className="kb-convview__scroll" />;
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

function mount() {
  return render(
    <ConvView
      sid="sid-1"
      presumed={false}
      harness="claude"
      termId="t1"
      termFontPx={14}
      stripRows={8}
      onStripRows={() => undefined}
      onClose={() => undefined}
      height={300}
      cellPx={17}
      maxStripRows={20}
      onFocusTerm={() => undefined}
    />,
  );
}

afterEach(() => {
  cleanup();
  scrollToEnd.mockClear();
});

describe("Latest", () => {
  it("shows while the list is not at its end, in the footer's row under the scroller, never over a line", () => {
    const { getByTestId, queryByTestId } = mount();
    const foot = getByTestId("convview-foot");
    expect(queryByTestId("convview-latest")).toBeNull();
    act(() => reportAtEnd(false));
    const latest = getByTestId("convview-latest");
    expect(latest.parentElement).toBe(foot);
    expect(getByTestId("convview-scroll").nextElementSibling).toBe(foot);
    fireEvent.click(latest);
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    act(() => reportAtEnd(true));
    expect(queryByTestId("convview-latest")).toBeNull();
    // The row exists in both states: the list never moves for it.
    expect(getByTestId("convview-foot")).toBe(foot);
  });
});

describe("the toolbar", () => {
  it("every icon button has a name and a title, and Close is the last one", () => {
    const { getByTestId } = mount();
    const buttons = Array.from(getByTestId("convview-bar").querySelectorAll<HTMLElement>("button"));
    for (const b of buttons) {
      expect(b.getAttribute("aria-label"), b.dataset.testid).toBeTruthy();
      expect(b.title, b.dataset.testid).toBeTruthy();
    }
    expect(buttons.at(-1)!.dataset.testid).toBe("convview-close");
  });

  it("the kind chips live in one group; the unengaged Find is the one input in the bar", () => {
    const { getByTestId, container } = mount();
    expect(getByTestId("convview-bar").querySelectorAll(".kb-convview__chips").length).toBe(1);
    expect(container.querySelectorAll('[data-testid="convview-find-input"]').length).toBe(1);
  });
});
