// SUBAGTURNS test helper: a synthetic in-memory `/view` that serves subagent transcripts (a sidecar
// by `agent`, a session's own turns without it) and the conversation probe. Content is invented.
import { vi } from "vitest";
import type { Turn } from "../../api/generated/Turn";

export interface FakeTranscript {
  turns: Turn[];
  /** What a read without the `lean` token serves instead of `turns` (the full shape). */
  full?: Turn[];
  /** The `subagent` member of an `agent` read (absent = available, not truncated). */
  available?: boolean;
  truncated?: boolean;
  /** Answer the turns read with this HTTP status instead. */
  status?: number;
}

export interface FakeDaemon {
  /** Every request path+query, in order. */
  calls: string[];
  /** The capture generation of each session, as the conversation probe names it. */
  gens: Record<string, string>;
  /** Keyed by `transcriptKey`. A read of a missing key is a 404. */
  transcripts: Record<string, FakeTranscript>;
  /** While set, a turns read waits here before it answers. */
  hold: Promise<void> | null;
}

/** `sid` for a session's own turns, `sid?agent=<id>` for one of its sidecars. */
export const transcriptKey = (sid: string, agent?: string | null): string => (agent ? `${sid}?agent=${agent}` : sid);

export function makeDaemon(transcripts: Record<string, FakeTranscript> = {}, gens: Record<string, string> = {}): FakeDaemon {
  return { calls: [], gens, transcripts, hold: null };
}

/** The requests that asked for turns (everything but the conversation probe), as parsed URLs. */
export function turnReads(d: FakeDaemon): URL[] {
  return d.calls.map((c) => new URL(c, "http://x")).filter((u) => (u.searchParams.get("fields") ?? "").split(",").includes("turns"));
}

/** The conversation probes, as parsed URLs. */
export function probes(d: FakeDaemon): URL[] {
  return d.calls.map((c) => new URL(c, "http://x")).filter((u) => u.searchParams.get("fields") === "conversation");
}

const answer = (status: number, body: unknown = {}) => ({ ok: status >= 200 && status < 300, status, statusText: "", json: async () => body });

/** Install a fetch stub that answers `/api/sessions/{sid}/view` from `d`. */
export function stubDaemon(d: FakeDaemon) {
  const fetchMock = vi.fn(async (input: string | URL | Request) => {
    const url = new URL(String(input), "http://x");
    d.calls.push(url.pathname + url.search);
    const m = /^\/api\/sessions\/([^/]+)\/view$/.exec(url.pathname);
    if (!m) return answer(404);
    const sid = decodeURIComponent(m[1]);
    const q = url.searchParams;
    const fields = (q.get("fields") ?? "").split(",");
    const base = { grammar: "session-view/1", session_id: sid, kb: "demo", artifact_id: "abc123def456", scrubbed: false, redactions: 0 };
    if (!fields.includes("turns")) {
      const gen = d.gens[sid];
      if (gen === undefined) return answer(404);
      return answer(200, {
        ...base,
        turns_total: 0,
        turns_returned: 0,
        conversation: {
          schema: "conversation/1",
          total: 0,
          from: null,
          next_cursor: null,
          capture_gen: gen,
          unchanged: q.get("conv_gen") === gen,
          rows: [],
        },
      });
    }
    if (d.hold) await d.hold;
    const agent = q.get("agent");
    const t = d.transcripts[transcriptKey(sid, agent)];
    if (!t) return answer(404);
    if (t.status !== undefined && t.status !== 200) return answer(t.status);
    const src = fields.includes("lean") ? t.turns : (t.full ?? t.turns);
    const spec = q.get("turns") ?? "40";
    let picked: Turn[];
    if (spec === "all") picked = src;
    else if (/^\d+$/.test(spec)) picked = src.slice(Math.max(0, src.length - Number(spec)));
    else {
      const [a, b] = spec.split("..").map(Number);
      picked = src.filter((x) => x.ordinal >= a && x.ordinal <= b);
    }
    return answer(200, {
      ...base,
      turns: picked,
      turns_total: src.length,
      turns_returned: picked.length,
      ...(agent !== null ? { subagent: { agent, available: t.available ?? true, truncated: t.truncated ?? false } } : {}),
    });
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}
