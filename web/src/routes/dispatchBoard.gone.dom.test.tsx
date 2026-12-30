// @vitest-environment jsdom
//
// ASKBAR - a press on a card whose question was answered elsewhere: the card goes, "Already answered" is said once,
// and nothing is an error; a request that is decided but not delivered gets no second card.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act as flush, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { DispatchAct } from "../api/dispatch";

const NOW = Math.floor(Date.now() / 1000);
let acts: DispatchAct[] = [];
let skipped: ReadonlySet<string> = new Set();
const info = vi.hoisted(() => vi.fn());
/** What a look at the terminal finds, and the live rows. */
const look = vi.hoisted(() => ({ asks: vi.fn(), rows: [] as unknown[] }));
vi.mock("../terminal/attach/attach", () => ({ agentAsks: (...a: unknown[]) => look.asks(...a) }));

vi.mock("../lib/toast", () => ({ toast: { info, ok: vi.fn(), err: vi.fn() } }));
vi.mock("../hooks/useDocumentTitle", () => ({ useDocumentTitle: () => {} }));
vi.mock("../hooks/useDispatch", () => ({
  useDispatch: () => ({ status: "ready", deniedStatus: null, error: null, acts, policy: { paused: false, hands_off: [] }, truncated: false }),
  useDispatchRules: () => null,
}));
const OFFER = {
  session_id: "s-keys",
  harness: "claude",
  tool: "Bash",
  allow_label: "Allow once",
  deny_label: "Deny",
  deny_note: "",
  consent_note: "",
  args_sha: "ab",
  blocked_since_unix: 5,
};
const NO_OFFER: unknown[] = [];
const OFFERS = [{ offer: OFFER, name: "demo" }];
vi.mock("../hooks/useKeysOffers", () => ({
  useKeysOffers: (_rows: unknown, skip: ReadonlySet<string>) => {
    skipped = skip;
    return skip.has("s-keys") ? NO_OFFER : OFFERS;
  },
}));
vi.mock("../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: look.rows, loading: false, error: false }) }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../hooks/useNowTick", () => ({ useNowTick: () => NOW * 1000 }));
vi.mock("../components/ConfirmProvider", () => ({ useConfirm: () => async () => true }));

import { queryClient } from "../api/queryClient";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import DispatchBoardRoute from "./dispatchBoard";

const permission = (seq: number, state: string, sid: string): DispatchAct => ({
  seq,
  id: `d-${seq}`,
  at: NOW - 10,
  kind: "answer",
  actor: { label: "claimed", kind: "session", id: sid, harness: "claude", strength: "claimed" },
  to: { session_id: sid, harness: "claude", cwd_basename: "repo" },
  parent: null,
  depth: 0,
  root: `d-${seq}`,
  consent: "operator",
  state,
  unconfirmed: false,
  text: "",
  answers: { tool: "Bash", args_sha: "ab", args_scrubbed: "cargo test" },
});

let detail = "";
beforeEach(() => {
  localStorage.clear();
  acts = [];
  info.mockReset();
  look.asks.mockReset().mockResolvedValue(false);
  look.rows = [{ session_id: "s-keys", term: "t1", harness: "claude", state: "working", blocked: true, blocked_since_unix: 5 }];
  queryClient.setQueryData(LIVE_SESSIONS_KEY, look.rows);
  detail = "d-1 is no longer the request you saw: it was answered or closed";
  vi.stubGlobal("fetch", async () => new Response(JSON.stringify({ type: "urn:kb:errors:stale-block", detail }), { status: 409 }));
});
afterEach(() => {
  cleanup();
  queryClient.clear();
  vi.unstubAllGlobals();
});

const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={["/dispatch"]}>
        <DispatchBoardRoute />
      </MemoryRouter>
    </QueryClientProvider>,
  );
const tap = async (id: string): Promise<void> => {
  await flush(async () => {
    fireEvent.click(screen.getByTestId(id));
    await new Promise((r) => setTimeout(r, 20));
  });
};

describe("a question that is gone", () => {
  it("the permission card goes, with one sentence", async () => {
    acts = [permission(1, "pending-operator", "s-keys")];
    mount();
    await tap("dispatch-perm-allow");
    expect(info).toHaveBeenCalledExactlyOnceWith("Already answered. Nothing was sent.");
    expect(screen.queryByTestId("dispatch-needs-row")).toBeNull();
    expect(screen.queryByTestId("dispatch-needs-error")).toBeNull();
  });

  it("the card of a terminal's own dialog goes too", async () => {
    detail = "the terminal shows no question: nothing was sent";
    mount();
    await tap("dispatch-keys-allow");
    expect(info).toHaveBeenCalledExactlyOnceWith("Already answered. Nothing was sent.");
    expect(screen.queryByTestId("dispatch-keys-card")).toBeNull();
  });

  it("a card whose hook left while the terminal still asks goes, and is not called answered", async () => {
    acts = [permission(1, "pending-operator", "s-keys")];
    look.asks.mockResolvedValue(true);
    mount();
    await tap("dispatch-perm-allow");
    expect(info).toHaveBeenCalledExactlyOnceWith("This card is closed. Nothing was sent. Look at the terminal.");
    expect(screen.queryByTestId("dispatch-needs-row")).toBeNull();
  });

  it("a question that kb does not see on the screen, but that may stand, keeps its card", async () => {
    detail = "the terminal shows no question: nothing was sent";
    look.asks.mockResolvedValue(true);
    vi.stubGlobal("fetch", async () => new Response(JSON.stringify({ type: "urn:kb:errors:stale-dialog", detail }), { status: 409 }));
    mount();
    await tap("dispatch-keys-allow");
    expect(info).not.toHaveBeenCalled();
    expect(screen.getByTestId("dispatch-keys-card").textContent).toContain("shows no question");
  });

  it("a request that changed keeps its card and says why", async () => {
    acts = [permission(1, "pending-operator", "s-keys")];
    detail = "d-1 is no longer the request you saw: the tool or arguments changed";
    mount();
    await tap("dispatch-perm-allow");
    expect(info).not.toHaveBeenCalled();
    expect(screen.getByTestId("dispatch-needs-error").textContent).toBe("The question changed. Nothing was sent. Check it and answer again.");
  });

  it("a request that is decided but did not reach its session gets no second card", () => {
    acts = [permission(1, "queued", "s-keys")];
    mount();
    expect([...skipped]).toEqual(["s-keys"]);
    expect(screen.queryByTestId("dispatch-keys-card")).toBeNull();
    expect(screen.queryByTestId("dispatch-needs-row")).toBeNull();
  });
});
