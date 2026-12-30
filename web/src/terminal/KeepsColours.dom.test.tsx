// @vitest-environment jsdom
// The line of a program that cannot follow the theme, and its three ways on.

import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

import { decodeTermRow, type TermRow } from "../api/terms";
import { __resetToasts, peekToasts } from "../lib/toast";
import { KeepsColours, STOP_POLL_MS } from "./KeepsColours";
import { endedOf } from "./pause/pauseTestKit";
import { resetTermStylesForTest, terminalKind } from "./termStyles";
import { beginLookRead, publishLooks, resetToldLookForTest } from "./toldLook";

const live = { id: "abcd1234", harness: "codex", cwd: "/w/a", session_id: "s-1", look: "dark" };
const row = (o: Record<string, unknown> = {}): TermRow => decodeTermRow({ ...live, ...o })!;
const paused = { ...live, ended: endedOf({ reason: "paused_manual", by: "operator" }) };
const stopping = { ...live, pausing: { phase: "pausing", deadline_unix: 2_000_000_000, by: "operator" } };

/** What the list answers, one read after the other; the last one stays. */
let lists: unknown[];
let sent: Array<{ what: string; body: unknown }>;
let pauseStatus: number;
/** Plain, so that an answer needs no real timer beside the fake ones. */
const json = (status: number, body: unknown): Response =>
  ({ ok: status < 300, status, statusText: "", json: async () => body }) as unknown as Response;

const mount = (term: TermRow | undefined): void => {
  publishLooks(beginLookRead(), true, term === undefined ? [] : [term]);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <KeepsColours term={term} place="over" />
    </QueryClientProvider>,
  );
};
/** In small steps: a timer that an answer sets has to be there before the clock goes on. */
const pass = (ms: number): Promise<void> =>
  act(async () => {
    for (let at = 0; at <= ms; at += 100) await vi.advanceTimersByTimeAsync(100);
  });

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  resetTermStylesForTest();
  resetToldLookForTest();
  __resetToasts();
  document.documentElement.setAttribute("data-kbc-theme", "kb-classic-light");
  lists = [];
  sent = [];
  pauseStatus = 202;
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      if (init?.method === "PUT") {
        sent.push({ what: url.slice(url.lastIndexOf("/") + 1), body: JSON.parse(String(init.body)) });
        return json(200, { look: "light", changed: true });
      }
      if (init?.method === "POST") {
        const what = url.slice(url.lastIndexOf("/") + 1);
        sent.push({ what, body: JSON.parse(String(init.body)) });
        return what === "pause" ? json(pauseStatus, { id: live.id, phase: "pausing", title: "Conflict" }) : json(200, { id: live.id });
      }
      if (url.endsWith("/api/terms")) return json(200, { terms: [lists.length > 1 ? lists.shift() : lists[0]], launch_look: true });
      return json(404, {});
    }),
  );
});
afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute("data-kbc-theme");
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("KeepsColours", () => {
  it("says which colours stay, only where that is so", () => {
    mount(row());
    expect(screen.getByRole("status").textContent).toBe("This program keeps its dark colours until it restarts.");
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Restart in light", "Show on light anyway", "Keep dark"]);
    for (const none of [row({ look: "light" }), row({ look: "light", look_follows: true }), row({ pane_dead: true }), undefined]) {
      cleanup();
      mount(none);
      expect(screen.queryByTestId("keeps-colours")).toBeNull();
    }
  });

  it("one that follows but is of the other kind offers the change, and Keep says no more", () => {
    mount(row({ harness: "claude", look_follows: true }));
    expect(screen.queryByTestId("keeps-colours")).toBeNull();
    expect(screen.getByRole("status").textContent).toBe("This terminal is dark.");
    expect(screen.getAllByRole("button").map((b) => b.textContent)).toEqual(["Change to light", "Keep dark"]);
    fireEvent.click(screen.getByTestId("other-colours-keep"));
    expect(screen.queryByTestId("other-colours")).toBeNull();
    expect(terminalKind(live.id)).toBe("dark");
    expect(sent).toEqual([]);
  });

  it("Change tells the program once, and the line goes at once", async () => {
    mount(row({ harness: "claude", look_follows: true }));
    fireEvent.click(screen.getByTestId("other-colours-change"));
    expect(screen.queryByTestId("other-colours")).toBeNull();
    expect(terminalKind(live.id)).toBe("light");
    await pass(0);
    expect(sent).toEqual([{ what: "look", body: { look: "light" } }]);
    expect(screen.queryByTestId("other-colours")).toBeNull();
  });

  it("offers no restart to one that would not come back", () => {
    for (const o of [{ session_id: null }, { harness: "shell" }]) {
      mount(row(o));
      expect(screen.queryByTestId("keeps-colours-restart")).toBeNull();
      expect(screen.getByTestId("keeps-colours-anyway")).toBeTruthy();
      cleanup();
    }
  });

  it("Show anyway draws it on the other ground, Keep says it is fine; neither sends anything", () => {
    mount(row());
    fireEvent.click(screen.getByTestId("keeps-colours-anyway"));
    expect(terminalKind(live.id)).toBe("light");
    expect(screen.queryByTestId("keeps-colours")).toBeNull();
    cleanup();
    localStorage.clear();
    resetTermStylesForTest();
    mount(row());
    fireEvent.click(screen.getByTestId("keeps-colours-keep"));
    expect(terminalKind(live.id)).toBe("dark");
    expect(screen.queryByTestId("keeps-colours")).toBeNull();
    expect(sent).toEqual([]);
  });

  it("Restart pauses it, waits until it has stopped and resumes it in the other kind, also when the page has gone", async () => {
    lists = [stopping, stopping, paused];
    mount(row());
    fireEvent.click(screen.getByTestId("keeps-colours-restart"));
    await pass(0);
    fireEvent.click(screen.getByTestId("keeps-colours-restart"));
    cleanup();
    await pass(STOP_POLL_MS * 4);
    expect(sent).toEqual([
      { what: "pause", body: {} },
      { what: "resume", body: { look: "light" } },
    ]);
    expect(peekToasts()).toEqual([]);
  });

  it("one that did not stop is not resumed, and it is said", async () => {
    lists = [stopping, live];
    mount(row());
    fireEvent.click(screen.getByTestId("keeps-colours-restart"));
    await pass(STOP_POLL_MS * 5);
    expect(sent.map((s) => s.what)).toEqual(["pause"]);
    expect(peekToasts().map((t) => t.msg)).toEqual(["It did not stop, so it keeps its colours."]);
  });

  it("a pause that was refused says so itself, and only that", async () => {
    pauseStatus = 502;
    lists = [live];
    mount(row());
    fireEvent.click(screen.getByTestId("keeps-colours-restart"));
    await pass(STOP_POLL_MS * 5);
    expect(sent.map((s) => s.what)).toEqual(["pause"]);
    expect(peekToasts()).toHaveLength(1);
    expect(peekToasts()[0].msg).toContain("Could not pause");
  });
});
