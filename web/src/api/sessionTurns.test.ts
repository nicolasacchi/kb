import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchSessionTurns, fetchTurnsWithGen, probeConversationGen } from "./sessions";

afterEach(() => vi.unstubAllGlobals());

const reply = (status: number, body: unknown = {}) =>
  vi.fn(async (_u: unknown) => ({ ok: status < 400, status, json: async () => body }));

describe("CVDATA fetchers", () => {
  it("fetchSessionTurns: exact query string, typed result, missing turns is []", async () => {
    const f = reply(200, { turns: [{ id: "t-1", ordinal: 3 }], turns_total: 9, turns_returned: 1 });
    vi.stubGlobal("fetch", f);
    const r = await fetchSessionTurns("s/1", "12..51");
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s%2F1/view?fields=turns&turns=12..51");
    expect(r).toMatchObject({ turnsTotal: 9, turnsReturned: 1 });
    expect(r.turns).toHaveLength(1);
    vi.stubGlobal("fetch", reply(200, { turns_total: 4 }));
    expect(await fetchSessionTurns("s", "all")).toEqual({ turns: [], turnsTotal: 4, turnsReturned: 0 });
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
    expect(String(f.mock.calls[0][0])).toBe("/api/sessions/s/view?fields=turns%2Cconversation&conv_limit=1&turns=40");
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
