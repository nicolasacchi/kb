import { describe, expect, it } from "vitest";
import type { Turn } from "../../api/generated/Turn";
import { unavailableTail, type TailResult, type TailTurnWire } from "../../api/convTail";
import { mergeTail, newestHeldId, reuseTail } from "./mergeTail";

const id = (n: number) => `t-${n.toString(16).padStart(12, "0")}`;

function held(n: number, over: Partial<Turn> = {}): Turn {
  return {
    id: id(n),
    ordinal: n,
    role: n % 2 === 0 ? "human" : "assistant",
    ts: `2026-01-01T00:00:${String(n).padStart(2, "0")}Z`,
    sidechain: false,
    agent_id: null,
    items: [{ item: "Prose", text: `held ${n}` }],
    raw_lines: [n],
    ...over,
  } as Turn;
}

function wire(n: number, over: Partial<TailTurnWire> = {}): TailTurnWire {
  return { ...held(n), ordinal: 0, provisional: false, stable: true, ...over } as TailTurnWire;
}

function tail(turns: TailTurnWire[], over: Partial<TailResult> = {}): TailResult {
  return {
    available: true,
    sessionId: "sid-1",
    turns,
    captureNewestTurnId: null,
    nextFrom: 0,
    size: 0,
    gap: false,
    asOfUnix: 100,
    requestedAfter: id(3),
    ...over,
  };
}

const HELD = [held(1), held(2), held(3)];

describe("mergeTail", () => {
  it("a capture wins by id: a tail turn the capture holds is dropped", () => {
    const m = mergeTail(HELD, tail([wire(3), wire(4)]), { sid: "sid-1" });
    expect(m.turns.map((t) => t.id)).toEqual([id(4)]);
    expect(m.replacements.size).toBe(0);
  });

  it("tail turns append after the newest captured turn with ordinals of their own, in tail order", () => {
    const m = mergeTail(HELD, tail([wire(4), wire(5), wire(6)]));
    expect(m.turns.map((t) => t.id)).toEqual([id(4), id(5), id(6)]);
    expect(m.turns.map((t) => t.ordinal)).toEqual([4, 5, 6]);
    expect(m.turns.every((t) => !("stable" in t))).toBe(true);
  });

  it("drops the tail up to the capture when one lands (the answer predates it but contains its newest turn)", () => {
    const landed = [...HELD, held(4), held(5)];
    const m = mergeTail(landed, tail([wire(4), wire(5), wire(6)], { requestedAfter: id(3) }));
    expect(m.turns.map((t) => t.id)).toEqual([id(6)]);
  });

  it("discards an answer that predates a capture and does not contain its newest turn", () => {
    const landed = [...HELD, held(4)];
    const m = mergeTail(landed, tail([wire(5)], { requestedAfter: id(3) }));
    expect(m.turns).toEqual([]);
    expect(m.gap).toBe(false);
  });

  it("discards an answer for another session", () => {
    const m = mergeTail(HELD, tail([wire(4)], { sessionId: "other" }), { sid: "sid-1" });
    expect(m.turns).toEqual([]);
  });

  it("an unavailable tail adds nothing", () => {
    expect(mergeTail(HELD, unavailableTail(id(3))).turns).toEqual([]);
    expect(mergeTail(HELD, undefined).turns).toEqual([]);
  });

  it("a gap shows no tail turn and says how many it hid (a lower bound)", () => {
    const m = mergeTail(HELD, tail([wire(9), wire(10)], { gap: true }));
    expect(m.gap).toBe(true);
    expect(m.turns).toEqual([]);
    expect(m.hidden).toBe(2);
  });

  it("the provisional turn is last, carries the mark, and is replaced in place by its growth", () => {
    const a = mergeTail(HELD, tail([wire(4), wire(5, { provisional: true, items: [{ item: "Prose", text: "a" }] })]));
    expect(a.provisionalId).toBe(id(5));
    expect(a.turns.map((t) => [t.id, t.provisional])).toEqual([
      [id(4), false],
      [id(5), true],
    ]);
    const b = mergeTail(HELD, tail([wire(4), wire(5, { provisional: true, items: [{ item: "Prose", text: "a bit more" }] })]));
    expect(b.turns.map((t) => t.id)).toEqual([id(4), id(5)]);
    expect(b.turns[1].ordinal).toBe(a.turns[1].ordinal);
    expect(b.turns[1].items).toEqual([{ item: "Prose", text: "a bit more" }]);
    // closed on the next poll: same id, same slot, no mark
    const c = mergeTail(HELD, tail([wire(4), wire(5)]));
    expect(c.turns.map((t) => [t.id, t.provisional])).toEqual([
      [id(4), false],
      [id(5), false],
    ]);
    expect(c.provisionalId).toBeUndefined();
  });

  it("only the last turn of an answer can be provisional", () => {
    const m = mergeTail(HELD, tail([wire(4, { provisional: true }), wire(5)]));
    expect(m.turns.map((t) => t.provisional)).toEqual([false, false]);
  });

  it("a provisional turn the capture holds only an earlier part of replaces the captured one in its slot", () => {
    const m = mergeTail(HELD, tail([wire(3, { provisional: true, items: [{ item: "Prose", text: "fresher" }] })]));
    expect(m.turns).toEqual([]);
    expect(m.provisionalId).toBe(id(3));
    const r = m.replacements.get(id(3));
    expect(r?.ordinal).toBe(3);
    expect(r?.items).toEqual([{ item: "Prose", text: "fresher" }]);
  });

  it("a closed turn the capture holds never replaces it", () => {
    const m = mergeTail(HELD, tail([wire(3, { items: [{ item: "Prose", text: "other" }] })]));
    expect(m.replacements.size).toBe(0);
    expect(m.turns).toEqual([]);
  });

  it("an unstable id is dropped once the newest captured turn is at least as new, and is never matched by id", () => {
    const fresh = wire(4, { stable: false, id: id(3), ts: "2026-01-01T00:00:09Z" });
    const m = mergeTail(HELD, tail([fresh]));
    // it shares an id with a held turn but is NOT matched by it: it is newer, so it shows
    expect(m.turns.map((t) => t.id)).toEqual([id(3)]);
    const old = wire(4, { stable: false, ts: "2026-01-01T00:00:03Z" });
    expect(mergeTail(HELD, tail([old])).turns).toEqual([]);
  });

  it("newestHeldId ignores sidechain turns and follows the highest ordinal", () => {
    expect(newestHeldId([held(1), held(2), held(9, { sidechain: true })])).toBe(id(2));
    expect(newestHeldId([])).toBeNull();
  });

  it("reuseTail keeps the previous object for a turn that said the same thing", () => {
    const a = mergeTail(HELD, tail([wire(4), wire(5, { provisional: true })]));
    const b = reuseTail(a, mergeTail(HELD, tail([wire(4), wire(5, { provisional: true, items: [{ item: "Prose", text: "more" }] })])));
    expect(b.turns[0]).toBe(a.turns[0]);
    expect(b.turns[1]).not.toBe(a.turns[1]);
  });

  it("reuseTail gives the previous merge back when a poll changed nothing, and only then", () => {
    const open = { provisional: true };
    const text = (t: string) => ({ ...open, items: [{ item: "Prose" as const, text: t }] });
    const poll = (turns: TailTurnWire[], over: Partial<TailResult> = {}) => mergeTail(HELD, tail(turns, over));
    const a = poll([wire(4), wire(5, open)]);
    expect(reuseTail(a, poll([wire(4), wire(5, open)], { asOfUnix: 103 }))).toBe(a);
    // the open turn grew, closed, or was followed by another one
    expect(reuseTail(a, poll([wire(4), wire(5, text("more"))]))).not.toBe(a);
    expect(reuseTail(a, poll([wire(4), wire(5)]))).not.toBe(a);
    expect(reuseTail(a, poll([wire(4), wire(5), wire(6, open)]))).not.toBe(a);
    // a gap opened, and more turns are behind it
    const gap = reuseTail(a, poll([wire(9)], { gap: true }));
    expect(gap.gap).toBe(true);
    expect(reuseTail(gap, poll([wire(9)], { gap: true }))).toBe(gap);
    expect(reuseTail(gap, poll([wire(9), wire(10)], { gap: true })).hidden).toBe(2);
    // the in-progress version of a captured turn
    const r = poll([wire(3, text("fresher"))]);
    expect(reuseTail(r, poll([wire(3, text("fresher"))]))).toBe(r);
    expect(reuseTail(r, poll([wire(3, text("fresher still"))])).replacements.get(id(3))?.items).toEqual([{ item: "Prose", text: "fresher still" }]);
  });
});
