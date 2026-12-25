// @vitest-environment jsdom
//
// HUBHOST — the Continue-in-terminal door: a link, for an admitted caller, to
// the terminal the session runs in or to the hub's launcher. It never POSTs.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";

const m = vi.hoisted(() => ({ identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));

import type { TermRow } from "../api/terms";
import { ContinueInTerminal, OpenTermsProvider, openTerms } from "./ContinueInTerminal";
import { ResumeInTerminal } from "./ResumeInTerminal";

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
function door(session: P["session"] = { session_id: "sid-1" }) {
  return render(
    <MemoryRouter>
      <ContinueInTerminal session={session} />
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
    expect(link()!.textContent).toBe("Open its terminal");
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
    fireEvent.click(a);
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});

describe("ResumeInTerminal (session page)", () => {
  const page = (over: Partial<React.ComponentProps<typeof ResumeInTerminal>> = {}) =>
    render(
      <MemoryRouter>
        <ResumeInTerminal sessionId="sid-1" hasLiveTerminal={false} {...over} />
      </MemoryRouter>,
    );
  it("renders the door inside the Resume section and never posts", () => {
    page();
    expect(screen.getByTestId("session-resume-term")).toBeTruthy();
    fireEvent.click(screen.getByTestId("continue-in-terminal"));
    expect(screen.queryByTestId("session-resume-term-go")).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();
  });
  it("renders nothing when the door is hidden", () => {
    page({ hasLiveTerminal: true });
    expect(screen.queryByTestId("session-resume-term")).toBeNull();
  });
});
