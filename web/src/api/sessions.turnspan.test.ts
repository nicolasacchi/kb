import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchConvRowEnd, fetchTurnSpan } from "./sessions";

function stub(status: number, body: unknown = {}) {
  const f = vi.fn(async (_url: string) => new Response(JSON.stringify(body), { status }));
  vi.stubGlobal("fetch", f);
  return f;
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("fetchTurnSpan", () => {
  it("asks exactly fields=turns&turns=A..B and returns the turns", async () => {
    const f = stub(200, { turns: [{ id: "t-1", ordinal: 6 }] });
    const r = await fetchTurnSpan("sid 1", { from: 6, to: 8 });
    expect(f.mock.calls[0][0]).toMatch(/\/api\/sessions\/sid%201\/view\?fields=turns&turns=6\.\.8$/);
    expect(r.kind === "ok" && r.turns).toHaveLength(1);
  });
  it("an open end asks the u32 maximum", async () => {
    const f = stub(200, { turns: [] });
    await fetchTurnSpan("s", { from: 15 });
    expect(f.mock.calls[0][0]).toMatch(/turns=15\.\.4294967295$/);
  });
  it("404 is none and 500 throws", async () => {
    stub(404);
    expect(await fetchTurnSpan("s", { from: 1, to: 2 })).toEqual({ kind: "none" });
    stub(500);
    await expect(fetchTurnSpan("s", { from: 1, to: 2 })).rejects.toThrow(/500/);
  });
});

describe("fetchConvRowEnd", () => {
  const conv = (rows: unknown[]) => ({ kb: "k", conversation: { rows } });
  it("asks two rows from n and reports the next anchor", async () => {
    const f = stub(200, conv([{ n: 6, id: "t-a" }, { n: 9, id: "t-b" }]));
    expect(await fetchConvRowEnd("s", 6)).toEqual({ kind: "ok", firstId: "t-a", nextN: 9 });
    expect(f.mock.calls[0][0]).toMatch(/conv_from=6&conv_limit=2/);
  });
  it("the last row has no next anchor; 404 is none", async () => {
    stub(200, conv([{ n: 15, id: "t-e" }]));
    expect(await fetchConvRowEnd("s", 15)).toEqual({ kind: "ok", firstId: "t-e", nextN: null });
    stub(404);
    expect(await fetchConvRowEnd("s", 15)).toEqual({ kind: "none" });
  });
});
