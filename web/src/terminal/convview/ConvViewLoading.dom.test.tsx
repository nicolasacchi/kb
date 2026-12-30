// @vitest-environment jsdom
// What the Conversation view says while it has nothing to draw yet, and after a read that failed: a loading card, then
// the failure with Retry, which reads again.

import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { forwardRef, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { makeServer, mkTurn, stubView } from "./convTurnsFixture.testutil";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(props: { blocks: readonly unknown[] }, _ref): ReactElement {
    return <div data-testid="convview-scroll" data-blocks={props.blocks.length} />;
  }),
}));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

import { ConvView } from "./ConvView";

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={qc}>
      <ConvView
        sid="sid-1"
        presumed={false}
        harness="claude"
        termId="t1"
        termFontPx={14}
        stripRows={8}
        onStripRows={() => undefined}
        onClose={() => undefined}
        height={400}
        cellPx={17}
        maxStripRows={20}
        onFocusTerm={() => undefined}
        collapsed={null}
      />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("a reader with nothing to draw yet", () => {
  it("says that the conversation is loading while the first read has not answered", async () => {
    vi.stubGlobal("fetch", vi.fn(() => new Promise<never>(() => undefined)));
    const r = mount();
    expect(r.getByTestId("convview-loading").textContent).toBe("Loading conversation");
    expect(r.queryByTestId("convview-error")).toBeNull();
    expect(r.queryByTestId("convview-empty")).toBeNull();
  });

  it("says that it could not be loaded, and Retry reads it again", async () => {
    const srv = makeServer([mkTurn(0)]);
    srv.status = 500;
    stubView(srv);
    const r = mount();
    await waitFor(() => expect(r.getByTestId("convview-error").textContent).toContain("Could not load the conversation"));
    expect(r.queryByTestId("convview-loading")).toBeNull();
    srv.status = 200;
    r.getByTestId("convview-retry").focus();
    fireEvent.click(r.getByTestId("convview-retry"));
    // The button goes away; the keyboard stays in the view.
    expect(document.activeElement).toBe(r.getByTestId("convview"));
    await waitFor(() => expect(r.getByTestId("convview-scroll").getAttribute("data-blocks")).not.toBe("0"));
    expect(r.queryByTestId("convview-error")).toBeNull();
    expect(r.queryByTestId("convview-loading")).toBeNull();
  });
});
