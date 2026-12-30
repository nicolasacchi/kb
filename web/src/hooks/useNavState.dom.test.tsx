// @vitest-environment jsdom
//
// HUBDOOR — useNavState: the blocked-terminal count behind the Terminals door.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { TermRow } from "../api/terms";
import type { LiveStatusRow } from "../api/sessions";
import { makeSnooze } from "../lib/snooze";
import { __resetSnoozes, addSnooze, removeSnooze } from "../lib/snoozeStore";

let admitted = true;
vi.mock("./useArtifactHost", () => ({
  useIdentity: () => ({ terminal_admitted: admitted }) as never,
}));

import { blockedTermCount, useNavItems, useNavState } from "./useNavState";

const row = (id: string, o: Partial<TermRow> = {}): TermRow => ({
  id,
  harness: "claude",
  cwd: "/w/a",
  started_unix: 1,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  ...o,
});

function Probe() {
  const s = useNavState();
  const items = useNavItems();
  return (
    <div>
      <span data-testid="n">{s.blockedTerms}</span>
      <span data-testid="adm">{String(s.terminalAdmitted)}</span>
      <span data-testid="ids">{items.map((i) => i.id).join(",")}</span>
    </div>
  );
}

const fetchSpy = vi.fn();
beforeEach(() => {
  admitted = true;
  fetchSpy.mockReset();
  fetchSpy.mockImplementation(async () => new Response(JSON.stringify({ terms: [] }), { status: 200 }));
  vi.stubGlobal("fetch", fetchSpy);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("blockedTermCount", () => {
  it("counts blocked rows that are still alive", () => {
    expect(blockedTermCount(undefined)).toBe(0);
    expect(blockedTermCount([])).toBe(0);
    expect(
      blockedTermCount([
        row("a", { blocked: true }),
        row("b", { blocked: true }),
        row("c", { blocked: true, pane_dead: true }),
        row("d", { blocked: false }),
        row("e"),
      ]),
    ).toBe(2);
  });

  it("the live row of a session wins over the list, both ways", () => {
    const live = (sid: string, blocked: boolean) => ({ session_id: sid, blocked, state: "working" }) as LiveStatusRow;
    const rows = [row("a", { session_id: "s-a", blocked: true }), row("b", { session_id: "s-b", blocked: false }), row("c", { session_id: "s-c", blocked: true })];
    // Answered; asks and the list does not know it yet; no live row.
    expect(blockedTermCount(rows, undefined, [live("s-a", false), live("s-b", true)])).toBe(2);
    expect(blockedTermCount(rows, undefined, [live("s-a", false), live("s-b", false), live("s-c", false)])).toBe(0);
  });

  it("a stale blocked row (its holder does not answer) is ended, not waiting on the operator", () => {
    expect(
      blockedTermCount([
        row("a", { blocked: true }),
        row("b", { blocked: true, stale: true }),
        row("c", { blocked: true, stale: true, pane_dead: true }),
      ]),
    ).toBe(1);
    expect(blockedTermCount([row("b", { blocked: true, stale: true })])).toBe(0);
  });
});

describe("useNavState", () => {
  it("renders with NO QueryClientProvider: count 0, no throw, no fetch", async () => {
    render(<Probe />);
    expect(screen.getByTestId("n").textContent).toBe("0");
    expect(screen.getByTestId("adm").textContent).toBe("true");
    expect(screen.getByTestId("ids").textContent).toContain("terminals");
    await new Promise((r) => setTimeout(r, 20));
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("with a provider, counts blocked live rows of the shared [\"terms\"] query", () => {
    const qc = new QueryClient();
    qc.setQueryData(["terms"], [
      row("a", { blocked: true }),
      row("b", { blocked: true }),
      row("c", { blocked: true, pane_dead: true }),
      row("d"),
    ]);
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("n").textContent).toBe("2");
  });

  it("follows the cache when the terms query changes", async () => {
    const qc = new QueryClient();
    qc.setQueryData(["terms"], [row("a", { blocked: true })]);
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("n").textContent).toBe("1");
    qc.setQueryData(["terms"], [row("a")]);
    await waitFor(() => expect(screen.getByTestId("n").textContent).toBe("0"));
  });

  it("not admitted: count 0 even with blocked rows cached, the query never fetches, no Terminals door", async () => {
    admitted = false;
    const qc = new QueryClient();
    qc.setQueryData(["terms"], [row("a", { blocked: true })]);
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("n").textContent).toBe("0");
    expect(screen.getByTestId("ids").textContent).not.toContain("terminals");
    await new Promise((r) => setTimeout(r, 20));
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("admitted with a provider and an empty cache: reads /api/terms once", async () => {
    const qc = new QueryClient();
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(fetchSpy).toHaveBeenCalledTimes(1));
    expect(String(fetchSpy.mock.calls[0][0])).toContain("/api/terms");
  });
});

// SNOOZE - the Terminals door does not count a terminal whose bound session is snoozed.
describe("useNavState and snooze", () => {
  it("excludes a snoozed session's terminal until it wakes", () => {
    localStorage.clear();
    __resetSnoozes();
    const live = { session_id: "s-a", state: "working", blocked: true, blocked_since_unix: 7 } as unknown as LiveStatusRow;
    const qc = new QueryClient();
    qc.setQueryData(["terms"], [row("a", { blocked: true, session_id: "s-a" }), row("b", { blocked: true, session_id: "s-b" })]);
    qc.setQueryData(["sessions", "live"], [live]);
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("n").textContent).toBe("2");
    act(() => addSnooze(makeSnooze(live, "1h", Date.now())));
    expect(screen.getByTestId("n").textContent).toBe("1");
    act(() => removeSnooze("s-a"));
    expect(screen.getByTestId("n").textContent).toBe("2");
    __resetSnoozes();
  });
});

// ELSEWHERE - the one number also has the sessions that wait in no terminal of kb.
describe("useNavState and what runs elsewhere", () => {
  const live = (sid: string, o: Partial<LiveStatusRow> = {}) =>
    ({ session_id: sid, source: "hook", state: "working", blocked: true, blocked_since_unix: 7, since_unix: 7, place: "outside", ...o }) as unknown as LiveStatusRow;
  const show = (rows: LiveStatusRow[]) => {
    const qc = new QueryClient();
    qc.setQueryData(["terms"], [row("a", { blocked: true, session_id: "s-a" })]);
    qc.setQueryData(["sessions", "live"], rows);
    render(
      <QueryClientProvider client={qc}>
        <Probe />
      </QueryClientProvider>,
    );
    return () => screen.getByTestId("n").textContent;
  };

  it("adds the ones outside kb and the helpers, and a terminal's own session once", () => {
    const n = show([live("s-a"), live("s-out"), live("s-in", { place: "inside" }), live("s-unknown", { place: undefined })]);
    expect(n()).toBe("3");
  });

  it("leaves a snoozed one out", () => {
    localStorage.clear();
    __resetSnoozes();
    const out = live("s-out");
    const n = show([out]);
    expect(n()).toBe("2");
    act(() => addSnooze(makeSnooze(out, "1h", Date.now())));
    expect(n()).toBe("1");
    __resetSnoozes();
  });

  it("a caller without terminals has no such number", () => {
    admitted = false;
    expect(show([live("s-out")])()).toBe("0");
  });
});
