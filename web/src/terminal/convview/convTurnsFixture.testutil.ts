// CVDATA test helper: a synthetic in-memory `/view` server. Content is invented.
import { vi } from "vitest";
import type { Turn } from "../../api/generated/Turn";

export function mkTurn(ordinal: number, over: Partial<Turn> = {}): Turn {
  return {
    id: `t-${String(ordinal).padStart(12, "0")}`,
    ordinal,
    role: "human",
    ts: null,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: `turn ${ordinal}` }],
    raw_lines: [ordinal],
    ...over,
  } as Turn;
}

export interface FakeServer {
  turns: Turn[];
  gen: string;
  /** Every request URL, in order. */
  calls: string[];
  /** Max simultaneous in-flight requests seen. */
  maxInFlight: number;
  /** Per-request latency in ms (0 = resolve on a microtask). */
  delayMs: number;
  status: number;
  /** Where other sessions part from this one (`ways_at`). */
  ways?: unknown[];
}

export function makeServer(turns: Turn[], gen = "g1"): FakeServer {
  return { turns, gen, calls: [], maxInFlight: 0, delayMs: 0, status: 200 };
}

/** Install a fetch stub that answers `/api/sessions/{sid}/view` from `srv`. */
export function stubView(srv: FakeServer) {
  let inFlight = 0;
  const fetchMock = vi.fn(async (input: string | URL | Request) => {
    const url = new URL(String(input), "http://x");
    srv.calls.push(url.pathname + url.search);
    inFlight += 1;
    srv.maxInFlight = Math.max(srv.maxInFlight, inFlight);
    try {
      if (srv.delayMs) await new Promise((r) => setTimeout(r, srv.delayMs));
      if (srv.status !== 200) return { ok: srv.status < 400, status: srv.status, json: async () => ({}) };
      const q = url.searchParams;
      const fields = (q.get("fields") ?? "").split(",");
      const spec = q.get("turns") ?? "40";
      let picked: Turn[];
      if (spec === "all") picked = srv.turns;
      else if (/^\d+$/.test(spec)) picked = srv.turns.slice(Math.max(0, srv.turns.length - Number(spec)));
      else {
        const [a, b] = spec.split("..").map(Number);
        picked = srv.turns.filter((t) => t.ordinal >= a && t.ordinal <= b);
      }
      const body: Record<string, unknown> = {
        grammar: "session-view/1",
        session_id: "sid-1",
        kb: "demo",
        artifact_id: "a",
        turns_total: srv.turns.length,
        turns_returned: picked.length,
      };
      if (fields.includes("turns")) body.turns = picked;
      if (fields.includes("conversation")) {
        body.conversation = {
          schema: "conversation/1",
          total: 0,
          from: null,
          next_cursor: null,
          capture_gen: srv.gen,
          unchanged: q.get("conv_gen") === srv.gen,
          rows: [],
        };
      }
      if (srv.ways !== undefined) body.ways_at = srv.ways;
      return { ok: true, status: 200, json: async () => body };
    } finally {
      inFlight -= 1;
    }
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}
