// @vitest-environment jsdom
//
// BPH A2/F1 - the 2026-12-22 blank page, replayed. NotifyHost is mounted app-wide OUTSIDE any
// error boundary, so a throw while rendering or in its effect blanks the whole app. Every hostile
// variant of the golden terminal rows (nulled, removed, wrong-typed fields) is seeded into the REAL
// ["terms"] query cache and NotifyHost / useNotifyTerms run against it: nothing may throw, and no
// error boundary or window `error` event may fire.
import { Component, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

vi.mock("../../hooks/useArtifactHost", () => ({
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));

import NotifyHost from "./NotifyHost";
import { useNotifyTerms } from "./useNotifyTerms";
import { __resetMarks } from "./attention";
import { decodeTermRow, type TermRow } from "../../api/terms";
import { termsQueryOptions } from "../useTerms";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { hostileVariants, loadTermsGoldens } from "../../test/hostileWire";

class Boundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    return this.state.failed ? <div data-testid="boundary-fallback">failed</div> : this.props.children;
  }
}

function hostileRows(): TermRow[] {
  const out: TermRow[] = [];
  for (const g of loadTermsGoldens()) {
    for (const v of hostileVariants(g)) {
      const r = decodeTermRow(v.row);
      if (r !== null) out.push(r);
    }
  }
  return out;
}

function seeded(rows: TermRow[]): QueryClient {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  qc.setQueryData(termsQueryOptions.queryKey, rows);
  qc.setQueryData(LIVE_SESSIONS_KEY, []);
  return qc;
}

const windowErrors: unknown[] = [];
const onError = (e: ErrorEvent) => {
  windowErrors.push(e.error ?? e.message);
  e.preventDefault();
};

beforeEach(() => {
  windowErrors.length = 0;
  window.addEventListener("error", onError);
  __resetMarks();
  localStorage.clear();
  // Nothing in these tests may reach the network: the seeded entries are fresh (staleTime).
  vi.stubGlobal("fetch", vi.fn(async () => new Response(JSON.stringify({ terms: [], sessions: [] }), { status: 200 })));
  // jsdom has no Notification API; the host only touches it when the tab is hidden and the operator opted in.
  vi.stubGlobal("Notification", undefined);
});
afterEach(() => {
  window.removeEventListener("error", onError);
  cleanup();
  vi.unstubAllGlobals();
});

describe("NotifyHost against hostile terminal rows", () => {
  it("mounts, and re-runs on every state flip, with no throw and no error-boundary fallback", async () => {
    const rows = hostileRows();
    expect(rows.length).toBeGreaterThan(80);
    const qc = seeded(rows);
    const view = render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/term/" + rows[0].id]}>
          <Boundary>
            <NotifyHost />
          </Boundary>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    // Second, third and fourth snapshots: every row blocked, then waiting+ended, then reversed -
    // the transitions path (asks / finished / summary toasts) runs over the hostile rows too.
    const flips: Array<(r: TermRow) => TermRow> = [
      (r) => ({ ...r, blocked: true, state: "waiting" }),
      (r) => ({ ...r, blocked: false, state: "finished", pane_dead: true }),
      (r) => ({ ...r, blocked: false, state: "working", pane_dead: false }),
    ];
    for (const f of flips) {
      await act(async () => {
        qc.setQueryData(termsQueryOptions.queryKey, rows.map(f));
      });
    }
    await act(async () => {
      qc.setQueryData(termsQueryOptions.queryKey, [...rows].reverse());
    });
    expect(view.queryByTestId("boundary-fallback")).toBeNull();
    expect(windowErrors).toEqual([]);
  });

  it("each golden's variants on their own", async () => {
    for (const g of loadTermsGoldens()) {
      const rows = hostileVariants(g)
        .map((v) => decodeTermRow(v.row))
        .filter((r): r is TermRow => r !== null);
      const qc = seeded(rows);
      const view = render(
        <QueryClientProvider client={qc}>
          <MemoryRouter>
            <Boundary>
              <NotifyHost />
            </Boundary>
          </MemoryRouter>
        </QueryClientProvider>,
      );
      await act(async () => {
        qc.setQueryData(
          termsQueryOptions.queryKey,
          rows.map((r) => ({ ...r, blocked: true })),
        );
      });
      expect(view.queryByTestId("boundary-fallback"), g.name).toBeNull();
      view.unmount();
    }
    expect(windowErrors).toEqual([]);
  });
});

describe("useNotifyTerms against hostile terminal rows", () => {
  it("hands the seeded rows through untouched", () => {
    const rows = hostileRows();
    const qc = seeded(rows);
    const { result } = renderHook(() => useNotifyTerms(true), {
      wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
    });
    expect(result.current.terms).toHaveLength(rows.length);
    expect(result.current.isLoading).toBe(false);
    expect(result.current.isError).toBe(false);
    expect(windowErrors).toEqual([]);
  });
});
