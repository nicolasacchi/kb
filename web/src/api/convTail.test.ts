import { afterEach, describe, expect, it, vi } from "vitest";
import { CONV_TAIL_SCHEMA, fetchConvTail, parseTail, unavailableTail } from "./convTail";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

interface Call {
  url: string;
  init?: RequestInit;
}

function mockFetch(handler: () => Response | Promise<Response>): Call[] {
  const calls: Call[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string | URL, init?: RequestInit) => {
      calls.push({ url: String(url), init });
      return handler();
    }),
  );
  return calls;
}

const body = (over: Record<string, unknown> = {}) => ({
  schema: CONV_TAIL_SCHEMA,
  available: true,
  session_id: "sid-1",
  turns: [
    {
      id: "t-aaaaaaaaaaaa",
      ordinal: 0,
      role: "assistant",
      ts: null,
      sidechain: false,
      agent_id: null,
      items: [{ item: "Prose", text: "synthetic" }],
      raw_lines: [],
      provisional: true,
      stable: true,
    },
  ],
  capture_newest_turn_id: "t-bbbbbbbbbbbb",
  next_from: 77,
  size: 99,
  gap: false,
  as_of_unix: 1_700_000_000,
  ...over,
});

const json = (status: number, b: unknown) => new Response(JSON.stringify(b), { status, headers: { "Content-Type": "application/json" } });

afterEach(() => vi.unstubAllGlobals());

describe("fetchConvTail", () => {
  it("asks the tail route with the intent header, `after` and `from`, and never ?raw", async () => {
    const calls = mockFetch(() => json(200, body()));
    const r = await fetchConvTail("term-1", "t-bbbbbbbbbbbb", 12);
    expect(calls).toHaveLength(1);
    expect(calls[0].url).toBe("/api/terms/term-1/conversation/tail?after=t-bbbbbbbbbbbb&from=12");
    expect(calls[0].url).not.toContain("raw");
    const h = calls[0].init?.headers as Record<string, string>;
    expect(h[TERMINAL_INTENT_HEADER]).toBe(TERMINAL_INTENT_VALUE);
    expect(r.available).toBe(true);
    expect(r.requestedAfter).toBe("t-bbbbbbbbbbbb");
    expect(r.nextFrom).toBe(77);
    expect(r.asOfUnix).toBe(1_700_000_000);
    expect(r.turns[0].provisional).toBe(true);
  });

  it("sends the cursor it is given and says what kind of answer came back", async () => {
    const calls = mockFetch(() => json(200, body({ cursor: "ab.2.1.0.-", turns: [], unchanged: true })));
    const same = await fetchConvTail("term-1", "t-bbbbbbbbbbbb", 12, undefined, "ab.1.1.0.-");
    expect(calls[0].url).toBe("/api/terms/term-1/conversation/tail?after=t-bbbbbbbbbbbb&from=12&cursor=ab.1.1.0.-");
    expect(same.available).toBe(true);
    expect(same.part).toBe("unchanged");
    expect(same.cursor).toBe("ab.2.1.0.-");
    expect(parseTail(body({ cursor: "ab.2.1.0.-", delta: true }), null).part).toBe("delta");
    const old = parseTail(body(), null);
    expect(old.part).toBeUndefined();
    expect(old.cursor).toBeUndefined();
  });

  it("says what was left behind, and from where on it can tell", () => {
    const r = parseTail(body({ rewound_turns: ["t-aaaaaaaaaaaa"], judged_from: "t-aaaaaaaaaaaa" }), null);
    expect(r.left).toEqual(["t-aaaaaaaaaaaa"]);
    expect(r.judgedFrom).toBe("t-aaaaaaaaaaaa");
    const old = parseTail(body(), null);
    expect(old.left ?? []).toEqual([]);
    expect(old.judgedFrom).toBeUndefined();
  });

  it("omits `after` only when none is held, and `from` when unknown", async () => {
    const calls = mockFetch(() => json(200, body()));
    await fetchConvTail("term-1", null, undefined);
    expect(calls[0].url).toBe("/api/terms/term-1/conversation/tail");
  });

  it("an unavailable answer keeps its closed reason", async () => {
    mockFetch(() => json(200, { schema: CONV_TAIL_SCHEMA, available: false, reason: "unsupported-harness", session_id: "s", turns: [], capture_newest_turn_id: null, next_from: 0, size: 0, gap: false, as_of_unix: 5 }));
    const r = await fetchConvTail("term-1", "t-bbbbbbbbbbbb", undefined);
    expect(r.available).toBe(false);
    expect(r.reason).toBe("unsupported-harness");
    expect(r.turns).toEqual([]);
  });

  it.each([
    ["a 500", () => json(500, { title: "x" })],
    ["a 400", () => json(400, { title: "x" })],
    ["a 404", () => new Response(null, { status: 404 })],
    ["a body off the contract", () => json(200, { hello: "world" })],
    ["a wrong schema", () => json(200, body({ schema: "kb-conv-tail/9" }))],
    ["turns that are not turns", () => json(200, body({ turns: [{ id: 3 }] }))],
  ])("%s is tail-unavailable and never throws", async (_n, h) => {
    mockFetch(h);
    const r = await fetchConvTail("term-1", "t-bbbbbbbbbbbb", undefined);
    expect(r).toEqual(unavailableTail("t-bbbbbbbbbbbb"));
    expect(r.reason).toBe("tail-unavailable");
  });

  it("a network failure is tail-unavailable and never throws", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("network down");
      }),
    );
    const r = await fetchConvTail("term-1", null, undefined);
    expect(r.available).toBe(false);
    expect(r.reason).toBe("tail-unavailable");
  });

  it("takes the words being written and the times, also before there is a transcript", () => {
    const writing = { secs: 24, blocks: [{ kind: "thinking", text: "hm" }, { kind: "text", text: "half an " }] };
    const r = parseTail(body({ writing, last_entry_unix: 100, last_answer_unix: 90 }), null);
    expect(r.writing).toEqual({ ...writing, cut: false });
    expect([r.lastEntryUnix, r.lastAnswerUnix]).toEqual([100, 90]);
    expect(parseTail(body({ writing: { ...writing, cut: true } }), null).writing?.cut).toBe(true);
    const first = parseTail({ schema: CONV_TAIL_SCHEMA, available: false, reason: "not-found", session_id: "s", turns: [], writing }, null);
    expect(first).toMatchObject({ available: false, reason: "not-found", sessionId: "s", writing });
  });

  it("an older daemon sends none of them, and words off their shape spoil nothing else", () => {
    const old = parseTail(body(), null);
    expect("writing" in old || "lastEntryUnix" in old || "lastAnswerUnix" in old).toBe(false);
    for (const writing of [null, "x", { secs: 1 }, { secs: "1", blocks: [] }, { secs: 1, blocks: [] }, { secs: 1, blocks: [null] }, { secs: 1, blocks: [{ kind: "html", text: "x" }] }]) {
      const r = parseTail(body({ writing }), null);
      expect(r.available, JSON.stringify(writing)).toBe(true);
      expect(r.turns).toHaveLength(1);
      expect(r.writing).toBeUndefined();
    }
  });

  it("an unknown reason word degrades to tail-unavailable", () => {
    const r = parseTail({ schema: CONV_TAIL_SCHEMA, available: false, reason: "surprise" }, null);
    expect(r.reason).toBe("tail-unavailable");
  });
});
