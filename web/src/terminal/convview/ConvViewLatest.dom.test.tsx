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
      scroller: () => null,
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
      rows={30}
      stripRows={8}
      onStripRows={() => undefined}
      onClose={() => undefined}
      height={300}
      cellPx={17}
      maxStripRows={20}
      onRawScrollback={() => undefined}
      onFocusTerm={() => undefined}
    />,
  );
}

afterEach(() => {
  cleanup();
  scrollToEnd.mockClear();
});

describe("Latest", () => {
  it("is absent at the end of the list, where the return hint takes its row", () => {
    const { queryByTestId } = mount();
    expect(queryByTestId("convview-latest")).toBeNull();
    expect(queryByTestId("convview-hint")).not.toBeNull();
  });

  it("appears when the list is not at its end, in the reserved row under the scroller, never inside it", () => {
    const { getByTestId, queryByTestId } = mount();
    act(() => reportAtEnd(false));
    const latest = getByTestId("convview-latest");
    const tail = getByTestId("convview-tail");
    expect(latest.parentElement).toBe(tail);
    // The row is the scroller's next sibling: it takes its own height, so the pill covers no row.
    expect(getByTestId("convview-scroll").nextElementSibling).toBe(tail);
    expect(getByTestId("convview-scroll").contains(latest)).toBe(false);
    expect(queryByTestId("convview-hint")).toBeNull();
    fireEvent.click(latest);
    expect(scrollToEnd).toHaveBeenCalledTimes(1);
    act(() => reportAtEnd(true));
    expect(queryByTestId("convview-latest")).toBeNull();
    // The row exists in both states: the clearance never appears or disappears under the reader.
    expect(getByTestId("convview-tail")).toBe(tail);
  });

  it("the hint wears the shared caption class", () => {
    const { getByTestId } = mount();
    expect(getByTestId("convview-hint").className).toContain("kb-convview__caption");
  });
});

describe("the toolbar", () => {
  it("Raw scrollback is a labelled icon button on every width, Back to live a labelled button", () => {
    const { getByTestId } = mount();
    const raw = getByTestId("convview-raw-scrollback");
    expect(raw.getAttribute("aria-label")).toBe("Raw scrollback");
    expect(raw.querySelector("svg")).not.toBeNull();
    expect(getByTestId("convview-back").textContent).toBe("Back to live");
  });

  it("the kind chips live in one group; the unengaged Find is the one input in the bar", () => {
    const { getByTestId, container } = mount();
    expect(getByTestId("convview-bar").querySelectorAll(".kb-convview__chips").length).toBe(1);
    expect(container.querySelectorAll('[data-testid="convview-find-input"]').length).toBe(1);
  });
});
