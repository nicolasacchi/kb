import { afterEach, describe, expect, it, vi } from "vitest";
import { fetchTurnPrompt, promptOfTurn } from "./turnText";

const turn = (ordinal: number, role: string, items: unknown[], sidechain = false) => ({
  id: `t-${ordinal}`, ordinal, role, ts: null, sidechain, agent_id: null, items, raw_lines: [],
});
const prose = (text: string) => ({ item: "Prose", text });
const tool = { item: "ToolCall", name: "Bash" };

function stub(status: number, body: unknown) {
  const f = vi.fn(async () => ({ ok: status < 400, status, json: async () => body }));
  vi.stubGlobal("fetch", f);
  return f;
}
afterEach(() => vi.unstubAllGlobals());

describe("promptOfTurn", () => {
  it("joins the human turn's Prose items and ignores tool items", () => {
    const view = { turns: [turn(3, "human", [prose("line one"), tool, prose("line two")])] };
    expect(promptOfTurn(view as never, 3)).toBe("line one\n\nline two");
  });
  it("only the turn with that ordinal and the human role counts", () => {
    const view = { turns: [turn(2, "human", [prose("other")]), turn(3, "assistant", [prose("answer")]), turn(3, "human", [prose("side")], true)] };
    expect(promptOfTurn(view as never, 3)).toBeNull();
  });
  it("no prose is null", () => {
    expect(promptOfTurn({ turns: [turn(3, "human", [tool])] } as never, 3)).toBeNull();
    expect(promptOfTurn({} as never, 3)).toBeNull();
  });
});

describe("fetchTurnPrompt", () => {
  it("asks for the one-turn window with an encoded sid and returns the full text", async () => {
    const long = "x".repeat(400);
    const f = stub(200, { turns: [turn(3, "human", [prose(long)])] });
    await expect(fetchTurnPrompt("a/b c", 3)).resolves.toBe(long);
    const url = String((f.mock.calls[0] as unknown[])[0]);
    expect(url).toContain("/api/sessions/a%2Fb%20c/view?fields=turns&turns=3..3");
  });
  it("a non-ok answer throws", async () => {
    stub(500, {});
    await expect(fetchTurnPrompt("s", 3)).rejects.toThrow();
  });
  it("a turn with no prose throws", async () => {
    stub(200, { turns: [turn(3, "human", [tool])] });
    await expect(fetchTurnPrompt("s", 3)).rejects.toThrow();
  });
});
