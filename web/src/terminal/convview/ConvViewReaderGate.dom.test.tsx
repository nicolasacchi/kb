// @vitest-environment jsdom
// MINORSPA (CONVREADER) - the session card and the kbs list that feed the code reader start only after
// the first turns window is in hand, so the turns request has the connection to itself on a phone.
// The hooks under test are REAL here (card, kbs, reader); the list and the other data hooks are faked.

import { cleanup, render } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { forwardRef, useImperativeHandle, type ReactElement } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const fake = vi.hoisted(() => ({ value: undefined as unknown }));

vi.mock("./ConvViewList", () => ({
  ConvViewList: forwardRef(function ConvViewListStub(_p: unknown, ref): ReactElement {
    useImperativeHandle(ref, () => ({ jumpTo: () => false, scrollToEnd: () => undefined, scrollByPx: () => undefined, isAtEnd: () => true, scroller: () => null }));
    return <div data-testid="convview-scroll" />;
  }),
}));
vi.mock("../../hooks/useConvTurns", () => ({
  useConvTurns: () => ({
    value: fake.value,
    query: { isError: false, isPending: false, refetch: vi.fn() },
    turnsByOrdinal: new Map(),
    total: 0,
    loadedFrom: undefined,
    visibleCount: 0,
    loadOlder: vi.fn(async () => undefined),
    loadThrough: vi.fn(async () => undefined),
    loadAll: vi.fn(async () => undefined),
  }),
}));
vi.mock("../../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useSessionRefs", () => ({
  useSessionFiles: () => ({ data: [] }),
  useSessionCommits: () => ({ data: [] }),
}));

import { ConvView } from "./ConvView";

const SID = "abcdef01-2345-6789-abcd-ef0123456789";

function tree(qc: QueryClient) {
  return (
    <QueryClientProvider client={qc}>
      <ConvView
        sid={SID}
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
      />
    </QueryClientProvider>
  );
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  fake.value = undefined;
});

describe("ConvView code-reader requests", () => {
  it("issue no card and no kbs request before the first turns window, then one each", async () => {
    const fetchFn = vi.fn(async (url: unknown) => {
      const u = String(url);
      if (u.includes("/card")) return new Response(JSON.stringify({ schema: "kb-session-card/1", session_id: SID, kb: "" }), { status: 200 });
      if (u.includes("/api/kbs")) return new Response("[]", { status: 200 });
      return new Response("{}", { status: 200 });
    });
    vi.stubGlobal("fetch", fetchFn);
    const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const count = (needle: string) => fetchFn.mock.calls.filter((c) => String(c[0]).includes(needle)).length;

    const { rerender } = render(tree(qc));
    await new Promise((r) => setTimeout(r, 30));
    expect(count("/card")).toBe(0);
    expect(count("/api/kbs")).toBe(0);

    fake.value = { total: 0, captureGen: "1000-0", windows: [] };
    rerender(tree(qc));
    await vi.waitFor(() => {
      expect(count("/card")).toBe(1);
      expect(count("/api/kbs")).toBe(1);
    });
  });
});
