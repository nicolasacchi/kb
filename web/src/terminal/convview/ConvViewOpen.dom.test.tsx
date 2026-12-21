// @vitest-environment jsdom
// CVPERF - what opening the Conversation view asks the daemon for. The hooks and the view are
// real; the daemon is a synthetic in-memory `/view` (content invented) with `/files` and
// `/commits` held open by hand, so the order of the requests and what gates the first paint
// can be pinned.

import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { Turn } from "../../api/generated/Turn";
import { OPEN_TURNS, WINDOW_TURNS } from "../../hooks/useConvTurns";
import { makeServer, mkTurn, stubView, type FakeServer } from "./convTurnsFixture.testutil";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

// CONVREADER: the link context needs no code reader here (it would otherwise need a query client).
vi.mock("./useConvCodeReader", () => ({ useConvCodeReader: () => ({ reader: undefined, reason: undefined }) }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

import { ConvView } from "./ConvView";

const SID = "sid-1";

function session(n: number): Turn[] {
  return Array.from({ length: n }, (_, i) =>
    i % 2 === 0
      ? mkTurn(i, { items: [{ item: "Prose", text: `prompt ${i}` }] })
      : mkTurn(i, { role: "assistant", items: [{ item: "Prose", text: `see src/a.ts for answer ${i}` }] }),
  );
}

interface Rig {
  srv: FakeServer;
  /** Every request path+query, in order, whatever the route. */
  log: string[];
  releaseView(): void;
  releaseRefs(): void;
}

function install(turns: Turn[], opts: { holdView?: boolean; holdRefs?: boolean } = {}): Rig {
  const srv = makeServer(turns, "g1");
  const base = stubView(srv);
  let releaseView = (): void => undefined;
  let releaseRefs = (): void => undefined;
  const viewGate = opts.holdView ? new Promise<void>((r) => (releaseView = r)) : Promise.resolve();
  const refsGate = opts.holdRefs ? new Promise<void>((r) => (releaseRefs = r)) : Promise.resolve();
  const rig: Rig = { srv, log: [], releaseView: () => releaseView(), releaseRefs: () => releaseRefs() };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL | Request) => {
      const url = new URL(String(input), "http://x");
      rig.log.push(url.pathname + url.search);
      if (url.pathname.endsWith("/files")) {
        await refsGate;
        return { ok: true, status: 200, json: async () => ({ files: [{ path: "src/a.ts" }] }) };
      }
      if (url.pathname.endsWith("/commits")) {
        await refsGate;
        return { ok: true, status: 200, json: async () => ({ commits: [] }) };
      }
      await viewGate;
      return base(input);
    }),
  );
  return rig;
}

function mount(qc: QueryClient) {
  return render(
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
        height={400}
        cellPx={17}
        maxStripRows={20}
        onRawScrollback={() => undefined}
        onFocusTerm={() => undefined}
      />
    </QueryClientProvider>,
  );
}

const client = () => new QueryClient({ defaultOptions: { queries: { retry: false } } });
// SUBAG: the subagent strip's own `/view?fields=subagents` read carries no turns; it is pinned apart below.
const views = (rig: Rig): URLSearchParams[] =>
  rig.log
    .filter((c) => c.includes("/view"))
    .map((c) => new URL(c, "http://x").searchParams)
    .filter((q) => q.get("fields") !== "subagents");
/** SUBAG: the strip's two reads (the sidecar rows and the session card). */
const stripReads = (rig: Rig): string[] =>
  rig.log.filter((c) => c.includes("fields=subagents") || c.split("?")[0].endsWith("/card"));
const refsCalls = (rig: Rig): string[] => rig.log.filter((c) => /\/(files|commits)$/.test(c.split("?")[0]));
const turnNodes = (c: HTMLElement): HTMLElement[] => Array.from(c.querySelectorAll<HTMLElement>('[data-testid="convview-turn"]'));

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("opening the view", () => {
  it("asks for ONE small window of turns, with nothing else in front of it", async () => {
    const rig = install(session(400), { holdView: true, holdRefs: true });
    const r = mount(client());
    // While the turns request is in flight nothing else has been asked for.
    await act(async () => {
      await new Promise<void>((res) => setTimeout(res, 20));
    });
    const asked = views(rig);
    expect(asked).toHaveLength(1);
    expect(asked[0].get("fields")).toBe("turns,conversation,lean");
    expect(asked[0].get("conv_limit")).toBe("1");
    expect(asked[0].get("turns")).toBe(String(OPEN_TURNS));
    expect(OPEN_TURNS).toBeLessThan(WINDOW_TURNS);
    expect(refsCalls(rig)).toEqual([]);
    expect(stripReads(rig)).toEqual([]);
    expect(turnNodes(r.container)).toHaveLength(0);

    await act(async () => rig.releaseView());
    await waitFor(() => expect(turnNodes(r.container)).toHaveLength(OPEN_TURNS));
    // SUBAG: the strip's reads start once the first window is in hand, one each.
    await waitFor(() => expect(stripReads(rig)).toHaveLength(2));
    expect(r.container.querySelector('[data-testid="convview-subagents"]')).toBeNull();
    // Still one /view request: no older window, no turns=all, no range.
    expect(views(rig)).toHaveLength(1);
    expect(r.container.querySelector('[data-testid="convview-caption"]')?.textContent).toContain(`last ${OPEN_TURNS} of 400`);
    expect(r.container.querySelector('[data-testid="convview-load-earlier"]')).not.toBeNull();
  });

  it("paints from the turns alone while the link lists are still pending, then decorates without a remount", async () => {
    const rig = install(session(400), { holdRefs: true });
    const r = mount(client());
    await waitFor(() => expect(turnNodes(r.container)).toHaveLength(OPEN_TURNS));
    // The refs were started after the first window and are still unanswered.
    await waitFor(() => expect(refsCalls(rig)).toHaveLength(2));
    const before = turnNodes(r.container);

    await act(async () => {
      rig.releaseRefs();
      await new Promise<void>((res) => setTimeout(res, 30));
    });
    const after = turnNodes(r.container);
    // The same row elements: the lists changed their decoration, nothing was remounted.
    expect(after).toHaveLength(before.length);
    after.forEach((n, i) => expect(n).toBe(before[i]));
    expect(views(rig)).toHaveLength(1);
  });

  it("a capture refetch asks for the held tail's newest turns only and keeps the rows it had", async () => {
    const rig = install(session(400));
    const qc = client();
    const r = mount(qc);
    await waitFor(() => expect(turnNodes(r.container)).toHaveLength(OPEN_TURNS));
    const before = turnNodes(r.container);

    rig.srv.turns = session(402);
    rig.srv.gen = "g2";
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["sessions", "conversation", SID] });
    });
    await waitFor(() => expect(turnNodes(r.container)).toHaveLength(OPEN_TURNS + 2));
    const refetch = views(rig).filter((q) => /^\d+\.\.\d+$/.test(q.get("turns") ?? ""));
    // 397 is the third from the end of the held window (388..399): an overlap anchor, not a window.
    expect(refetch.map((q) => q.get("turns"))).toEqual(["397..4294967295"]);
    expect(views(rig).some((q) => q.get("turns") === String(WINDOW_TURNS))).toBe(false);
    // The rows that were there are the very same elements.
    const after = turnNodes(r.container);
    before.forEach((n) => expect(after).toContain(n));
  });
});
