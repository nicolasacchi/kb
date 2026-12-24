import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchFullTurn, fetchSessionTurns, fetchTurnsWithGen, probeConversationGen } from "./sessions";

afterEach(() => vi.unstubAllGlobals());

const reply = (status: number, body: unknown = {}) =>
  vi.fn(async (_u: unknown) => ({ ok: status < 400, status, json: async () => body }));

describe("CVDATA fetchers", () => {
  it("fetchSessionTurns: exact query string, typed result, missing turns is []", async () => {
    const f = reply(200, { turns: [{ id: "t-1", ordinal: 3 }], turns_total: 9, turns_returned: 1 });
    vi.stubGlobal("fetch", f);
    const r = await fetchSessionTurns("s/1", "12..51");
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s%2F1/view?fields=turns%2Clean&turns=12..51");
    expect(r).toMatchObject({ turnsTotal: 9, turnsReturned: 1 });
    expect(r.turns).toHaveLength(1);
    vi.stubGlobal("fetch", reply(200, { turns_total: 4 }));
    expect(await fetchSessionTurns("s", "all")).toEqual({ turns: [], turnsTotal: 4, turnsReturned: 0 });
  });

  it("TURNSLIM: every read of a session's turns sends the lean token, turns=all included", async () => {
    const f = reply(200, { turns: [], turns_total: 0 });
    vi.stubGlobal("fetch", f);
    await fetchSessionTurns("s", "40");
    await fetchSessionTurns("s", "all");
    await fetchTurnsWithGen("s", "all");
    await fetchTurnsWithGen("s", "5..4294967295");
    const urls = f.mock.calls.map((c) => new URL(String(c[0]), "http://x").searchParams);
    expect(urls.map((u) => u.get("fields"))).toEqual(["turns,lean", "turns,lean", "turns,conversation,lean", "turns,conversation,lean"]);
  });

  it("TURNSLIM: an old daemon that ignores the token answers the full shape and it is used as is", async () => {
    const full = { id: "t-1", ordinal: 3, raw_lines: [3], items: [{ item: "ToolCall", input_view: { kind: "Small", pretty: "x" } }] };
    vi.stubGlobal("fetch", reply(200, { turns: [full], turns_total: 9, turns_returned: 1 }));
    const r = await fetchSessionTurns("s", "40");
    expect(r.turns[0]).toBe(full);
  });

  it("TURNSLIM fetchFullTurn: one ordinal in the full shape, null when absent or 404", async () => {
    const f = reply(200, { turns: [{ id: "t-1", ordinal: 7 }, { id: "t-2", ordinal: 8 }] });
    vi.stubGlobal("fetch", f);
    expect((await fetchFullTurn("s", 7))?.id).toBe("t-1");
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s/view?fields=turns&turns=7..7");
    expect(await fetchFullTurn("s", 99)).toBeNull();
    vi.stubGlobal("fetch", reply(404));
    expect(await fetchFullTurn("s", 7)).toBeNull();
    vi.stubGlobal("fetch", reply(500));
    await expect(fetchFullTurn("s", 7)).rejects.toThrow(/500/);
  });

  it("fetchSessionTurns: 404 is empty, other failures throw", async () => {
    vi.stubGlobal("fetch", reply(404));
    expect(await fetchSessionTurns("s", "40")).toEqual({ turns: [], turnsTotal: 0, turnsReturned: 0 });
    vi.stubGlobal("fetch", reply(500));
    await expect(fetchSessionTurns("s", "40")).rejects.toThrow(/500/);
  });

  it("fetchTurnsWithGen: asks for turns+conversation and returns the response's own capture_gen", async () => {
    const f = reply(200, { turns: [], turns_total: 7, conversation: { capture_gen: "55-7" } });
    vi.stubGlobal("fetch", f);
    const r = await fetchTurnsWithGen("s", 40);
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s/view?fields=turns%2Cconversation%2Clean&conv_limit=1&turns=40");
    expect(r).toEqual({ turns: [], turnsTotal: 7, captureGen: "55-7" });
  });

  it("fetchTurnsWithGen: 404 is null, other failures throw", async () => {
    vi.stubGlobal("fetch", reply(404));
    expect(await fetchTurnsWithGen("s", 40)).toBeNull();
    vi.stubGlobal("fetch", reply(503));
    await expect(fetchTurnsWithGen("s", 40)).rejects.toThrow(/503/);
  });

  it("probeConversationGen: sends conv_gen on a conversation-only read", async () => {
    const f = reply(200, { conversation: { capture_gen: "55-7", unchanged: true } });
    vi.stubGlobal("fetch", f);
    const r = await probeConversationGen("s", "55-7");
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s/view?fields=conversation&conv_limit=1&conv_gen=55-7");
    expect(r).toEqual({ unchanged: true, captureGen: "55-7" });
  });

  it("probeConversationGen: a missing conversation is changed, 404 is changed, 500 throws", async () => {
    vi.stubGlobal("fetch", reply(200, {}));
    expect(await probeConversationGen("s", "g")).toEqual({ unchanged: false, captureGen: "" });
    vi.stubGlobal("fetch", reply(404));
    expect((await probeConversationGen("s", "g")).unchanged).toBe(false);
    vi.stubGlobal("fetch", reply(500));
    await expect(probeConversationGen("s", "g")).rejects.toThrow(/500/);
  });
});
