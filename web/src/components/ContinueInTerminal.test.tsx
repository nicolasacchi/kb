// @vitest-environment jsdom
//
// HUBHOST/WAYS — the one door from a session: a link, for an admitted caller, to
// the terminal the session runs in or to the hub's launcher. It never POSTs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";

const m = vi.hoisted(() => ({ identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));

import type { TermRow } from "../api/terms";
import { LiveTerminal, MOUSE } from "../terminal/focusTestKit";
import { ContinueInTerminal, OpenTermsProvider, openTerms } from "./ContinueInTerminal";

let fetchSpy: ReturnType<typeof vi.fn>;
let terms: Record<string, unknown>[];
beforeEach(() => {
  m.identity = { terminal_admitted: true };
  terms = [];
  fetchSpy = vi.fn(async () => new Response(JSON.stringify({ terms }), { status: 200 }));
  vi.stubGlobal("fetch", fetchSpy);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

type P = React.ComponentProps<typeof ContinueInTerminal>;
function door(session: P["session"] = { session_id: "sid-1" }, known?: string) {
  return render(
    <MemoryRouter>
      <ContinueInTerminal session={session} known={known} />
    </MemoryRouter>,
  );
}
/** Below the page's one read of the terminals. */
function doorBeside(session: P["session"]) {
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <MemoryRouter>
        <OpenTermsProvider>
          <ContinueInTerminal session={session} />
        </OpenTermsProvider>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}
const link = () => screen.queryByTestId("continue-in-terminal");

describe("which session has a door", () => {
  it("a session id that is not a plain token has none", () => {
    door({ session_id: "-bad" });
    expect(link()).toBeNull();
    cleanup();
    door({ session_id: "a/b" });
    expect(link()).toBeNull();
  });

  it("not admitted, or identity not loaded -> hidden, and the terminals are not read", () => {
    m.identity = { terminal_admitted: false };
    doorBeside({ session_id: "sid-1" });
    expect(link()).toBeNull();
    cleanup();
    m.identity = null;
    doorBeside({ session_id: "sid-1" });
    expect(link()).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("one that runs in a terminal leads to it", async () => {
    terms = [{ id: "t1", session_id: "runs" }];
    // A part of a long session runs where the session does.
    doorBeside({ session_id: "runs-p02", segment_of: "runs" });
    await waitFor(() => expect(link()!.getAttribute("href")).toBe("/terminals/t1"));
    expect(link()!.textContent).toBe("Open terminal");
  });

  it.each(["claude", "omp"])("a %s session that is live but has no terminal of kb still goes on in the launcher", async (harness) => {
    // Another session runs in a terminal; this one does not, and the page never guesses where it runs instead.
    terms = [{ id: "t1", session_id: "other", harness }];
    doorBeside({ session_id: "live-1" });
    await waitFor(() => expect(fetchSpy).toHaveBeenCalled());
    await new Promise((r) => setTimeout(r, 0));
    expect(link()!.textContent).toBe("Go on");
    expect(link()!.getAttribute("href")).toBe("/terminals?launch=1&resume=live-1");
  });

  it.each(["claude", "omp"])("a %s session in a terminal opens that one", async (harness) => {
    terms = [{ id: "t9", session_id: "sid-9", harness }];
    doorBeside({ session_id: "sid-9" });
    await waitFor(() => expect(link()!.textContent).toBe("Open terminal"));
    expect(link()!.getAttribute("href")).toBe("/terminals/t9");
  });

  it("the terminal the page was told of needs no read of the terminals", () => {
    door({ session_id: "sid-1" }, "t5");
    expect(link()!.textContent).toBe("Open terminal");
    expect(link()!.getAttribute("href")).toBe("/terminals/t5");
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("a session does not run in a terminal that ended", () => {
    const rows = [
      { id: "t1", session_id: "runs" },
      { id: "t2", session_id: "over", pane_dead: true },
      { id: "t3", session_id: "gone", stale: true },
      { id: "t4", session_id: null },
    ] as Partial<TermRow>[] as TermRow[];
    expect([...openTerms(rows)]).toEqual([["runs", "t1"]]);
  });
});

describe("the link", () => {
  it("points at the exact deep link and sends nothing on click", () => {
    door({ session_id: "abc.1_2-3" });
    const a = link()!;
    expect(a.getAttribute("href")).toBe("/terminals?launch=1&resume=abc.1_2-3");
    expect(a.textContent).toBe("Go on");
    expect(a.title).toBe("Opens the launcher with this session. Nothing starts until you confirm.");
    fireEvent.click(a);
    expect(fetchSpy).not.toHaveBeenCalled();
  });

  it("a press on Open terminal puts the keyboard in that terminal", () => {
    render(
      <MemoryRouter initialEntries={["/sessions/sid-1"]}>
        <Routes>
          <Route path="/sessions/:sid" element={<ContinueInTerminal session={{ session_id: "sid-1" }} known="t1" />} />
          <Route path="/terminals/:id" element={<LiveTerminal id="t1" />} />
        </Routes>
      </MemoryRouter>,
    );
    fireEvent.click(link()!, MOUSE);
    expect(document.activeElement).toBe(screen.getByTestId("input-t1"));
  });
});

// ELSEWHERE - a session that runs in no terminal of kb is not gone on with: that would start a second copy.
describe("a session that runs elsewhere", () => {
  let live: Record<string, unknown>[];
  const row = (o: Record<string, unknown> = {}) => ({
    session_id: "sid-1",
    harness: "claude",
    holder: "agent",
    state: "working",
    source: "hook",
    since_unix: 1,
    since_secs: 1,
    blocked: false,
    ...o,
  });
  const busy = () => screen.queryByTestId("running-elsewhere");
  beforeEach(() => {
    live = [];
    fetchSpy = vi.fn(async (url: unknown) =>
      new Response(JSON.stringify(String(url).includes("live-status") ? { sessions: live } : { terms }), { status: 200 }),
    );
    vi.stubGlobal("fetch", fetchSpy);
  });
  const settled = async () => {
    await waitFor(() => expect(fetchSpy.mock.calls.some((c) => String(c[0]).includes("live-status"))).toBe(true));
    await new Promise((r) => setTimeout(r, 0));
  };

  it.each([
    ["claude", "outside", "running outside kb"],
    ["omp", "outside", "running outside kb"],
    ["claude", "inside", "running inside a terminal"],
    ["omp", "inside", "running inside a terminal"],
  ])("%s, %s: plain words, and no way to start a second copy", async (harness, place, words) => {
    live = [row({ harness, place })];
    doorBeside({ session_id: "sid-1" });
    await waitFor(() => expect(busy()?.textContent).toBe(words));
    expect(link()).toBeNull();
    expect(screen.queryByRole("link")).toBeNull();
  });

  it("a part of a long session is busy where the session is", async () => {
    live = [row({ place: "outside" })];
    doorBeside({ session_id: "sid-1-p02", segment_of: "sid-1" });
    await waitFor(() => expect(busy()).not.toBeNull());
  });

  it("one that runs in a terminal of kb leads to it, whatever else is said", async () => {
    live = [row({ place: "outside" })];
    terms = [{ id: "t1", session_id: "sid-1" }];
    doorBeside({ session_id: "sid-1" });
    await settled();
    await waitFor(() => expect(link()?.textContent).toBe("Open terminal"));
    expect(busy()).toBeNull();
  });

  it.each(["claude", "omp"])("a %s session that was silent for the night in its own terminal leads to that terminal", async (harness) => {
    live = [row({ harness, state: "presumed_ended", place: "terminal", term: "t1" })];
    // The row of the terminal has forgotten which session it is.
    terms = [{ id: "t1", session_id: null }];
    doorBeside({ session_id: "sid-1" });
    await waitFor(() => expect(link()?.textContent).toBe("Open terminal"));
    expect(link()!.getAttribute("href")).toBe("/terminals/t1");
    cleanup();
    terms = [{ id: "t1", session_id: null, pane_dead: true }];
    doorBeside({ session_id: "sid-1" });
    await settled();
    await waitFor(() => expect(link()?.textContent).toBe("Go on"));
  });

  it.each(
    ["claude", "omp"].flatMap((harness) => [
      [harness, "was silent for the night", { state: "presumed_ended", since_secs: 9 * 3600 }],
      [harness, "was silent for two days", { state: "presumed_ended", since_secs: 48 * 3600 }],
      [harness, "is known from its saved copy alone", { state: "presumed_ended", source: "capture" }],
      [harness, "went quiet", { state: "cold" }],
    ] as const),
  )("a %s session that %s and still runs outside has no Go on", async (harness, _name, o) => {
    live = [row({ harness, place: "outside", ...o })];
    doorBeside({ session_id: "sid-1" });
    await waitFor(() => expect(busy()?.textContent).toBe("running outside kb"));
    expect(link()).toBeNull();
  });

  it.each([
    ["nobody knows where it runs", {}],
    ["it does not run any more", { state: "presumed_ended" }],
  ])("Go on is there when %s, and asks for no second copy", async (_name, o) => {
    live = [row(o)];
    doorBeside({ session_id: "sid-1" });
    await settled();
    expect(link()!.textContent).toBe("Go on");
    expect(link()!.getAttribute("href")).toBe("/terminals?launch=1&resume=sid-1");
    expect(busy()).toBeNull();
  });
});
