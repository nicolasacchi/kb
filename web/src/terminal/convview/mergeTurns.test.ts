import { describe, expect, it } from "vitest";
import { mkTurn } from "./convTurnsFixture.testutil";
import {
  addWindow,
  continuesHeld,
  heldCount,
  loadedFrom,
  mergeTurns,
  normalizeWindows,
  sameTurn,
  visibleTurnCount,
  windowOf,
  type ConvTurnsValue,
} from "./mergeTurns";

const range = (a: number, b: number) => Array.from({ length: b - a + 1 }, (_, i) => mkTurn(a + i));
const held = (a: number, b: number, total: number, gen = "g1"): ConvTurnsValue => ({
  total,
  captureGen: gen,
  windows: [windowOf(range(a, b))],
});

describe("what was left behind", () => {
  const id = (n: number): string => mkTurn(n).id;

  it("the newest answer says it for every turn, also for held ones it does not send again", () => {
    const prev: ConvTurnsValue = { ...held(0, 9, 10), left: { ids: [id(1)], notes: [{ turn_id: id(1), text: "no" }] } };
    const v = mergeTurns(prev, { total: 12, captureGen: "g2", turns: range(8, 11), left: { ids: [id(1), id(4), id(9)], notes: [] } });
    expect(v.windows[0].turns).toHaveLength(12);
    expect(v.left).toEqual({ ids: [id(1), id(4), id(9)], notes: [{ turn_id: id(1), text: "no" }] });
    // Said no more: the person went back to it.
    expect(mergeTurns(v, { total: 12, captureGen: "g3", turns: range(10, 11) }).left).toBeUndefined();
  });

  it("an older page says it too, and an answer that does not speak of it changes nothing", () => {
    const prev: ConvTurnsValue = { ...held(8, 9, 10), left: { ids: [id(2)], notes: [] } };
    expect(addWindow(prev, [mkTurn(8)]).left?.ids).toEqual([id(2)]);
    const page = addWindow(prev, range(0, 7), undefined, { ids: [id(2)], notes: [{ turn_id: id(2), text: "no" }] });
    expect(page.left?.notes).toHaveLength(1);
  });
});

describe("mergeTurns", () => {
  it("first load: the tail is the only window", () => {
    const v = mergeTurns(undefined, { total: 10, captureGen: "g1", turns: range(6, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 6, to: 9 });
    expect(v).toMatchObject({ total: 10, captureGen: "g1" });
  });

  it("append: new tail extends and older windows are kept", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const v = mergeTurns(prev, { total: 12, captureGen: "g2", turns: range(8, 11) });
    expect(v.windows.map((w) => [w.from, w.to])).toEqual([
      [0, 3],
      [6, 11],
    ]);
    expect(v.windows[1].turns.map((t) => t.ordinal)).toEqual([6, 7, 8, 9, 10, 11]);
    expect(v.captureGen).toBe("g2");
    expect(v.total).toBe(12);
  });

  it("append bridging a held older window unions into one contiguous window", () => {
    const prev: ConvTurnsValue = { total: 10, captureGen: "g1", windows: [windowOf(range(4, 9))] };
    const v = mergeTurns(prev, { total: 10, captureGen: "g1", turns: range(0, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 0, to: 9 });
  });

  it("rewind: an overlapping ordinal with a different id drops the older windows", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const tail = range(6, 9).map((t, i) => (i === 2 ? { ...t, id: "t-rewound00000" } : t));
    const v = mergeTurns(prev, { total: 10, captureGen: "g2", turns: tail });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0].turns).toEqual(tail);
  });

  it("total shrink drops the older windows even when ids still match", () => {
    const prev: ConvTurnsValue = {
      total: 10,
      captureGen: "g1",
      windows: [windowOf(range(0, 3)), windowOf(range(6, 9))],
    };
    const v = mergeTurns(prev, { total: 8, captureGen: "g2", turns: range(6, 9) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 6, to: 9 });
  });

  it("no overlap at all cannot be verified, so only the tail survives", () => {
    const v = mergeTurns(held(0, 9, 10), { total: 60, captureGen: "g2", turns: range(20, 59) });
    expect(v.windows).toHaveLength(1);
    expect(v.windows[0]).toMatchObject({ from: 20, to: 59 });
  });

  it("does not mutate its inputs", () => {
    const prev = held(0, 9, 10);
    const snap = JSON.stringify(prev);
    mergeTurns(prev, { total: 11, captureGen: "g2", turns: range(5, 10) });
    expect(JSON.stringify(prev)).toBe(snap);
  });
});

describe("window helpers", () => {
  it("normalizeWindows unions overlapping and adjacent ranges only", () => {
    const w = normalizeWindows([windowOf(range(10, 12)), windowOf(range(0, 3)), windowOf(range(4, 6))]);
    expect(w.map((x) => [x.from, x.to])).toEqual([
      [0, 6],
      [10, 12],
    ]);
  });

  it("addWindow keeps the REQUESTED bounds so an empty sparse range still advances the cursor", () => {
    const v = addWindow(held(80, 99, 100), [], { from: 40, to: 79 });
    expect(loadedFrom(v)).toBe(40);
    expect(v.windows).toHaveLength(1);
  });

  it("counts: visible excludes sidechain, held counts everything", () => {
    const v: ConvTurnsValue = {
      total: 4,
      captureGen: "g",
      windows: [windowOf([mkTurn(0), mkTurn(1, { sidechain: true }), mkTurn(2, { sidechain: true }), mkTurn(3)])],
    };
    expect(visibleTurnCount(v)).toBe(2);
    expect(heldCount(v)).toBe(4);
    expect(visibleTurnCount(undefined)).toBe(0);
    expect(loadedFrom(undefined)).toBeUndefined();
  });
});

describe("mergeTurns object reuse (CVPERF)", () => {
  const heldValue = (): ConvTurnsValue => held(0, 9, 10);

  it("an unchanged fetched turn is the HELD object; a changed one is the new object", () => {
    const prev = heldValue();
    const byOrd = new Map(prev.windows[0].turns.map((t) => [t.ordinal, t]));
    const grown = mkTurn(9, { items: [{ item: "Prose", text: "turn 9, longer now" }] });
    const fresh = [...range(6, 8), grown, mkTurn(10)];
    const v = mergeTurns(prev, { total: 11, captureGen: "g2", turns: fresh });
    const out = new Map(v.windows[0].turns.map((t) => [t.ordinal, t]));
    for (const o of [6, 7, 8]) expect(out.get(o)).toBe(byOrd.get(o));
    expect(out.get(9)).toBe(grown);
    expect(out.get(9)).not.toBe(byOrd.get(9));
    expect(out.get(10)?.ordinal).toBe(10);
    // Older held turns outside the fetched window keep their identity too.
    expect(out.get(0)).toBe(byOrd.get(0));
  });

  it("a turn whose raw_lines or one nested field differ is replaced, an equal deep copy is not", () => {
    const tool = (raw: string) => ({
      item: "ToolCall",
      name: "Bash",
      kind: "shell",
      headline: "ls",
      input_view: { kind: "Small", pretty: "" },
      result: { preview: "ok", is_error: false, raw },
      unpaired: false,
      path_for_link: null,
    });
    const a = mkTurn(5, { role: "assistant", items: [tool("one") as never] });
    const prev: ConvTurnsValue = { total: 6, captureGen: "g1", windows: [windowOf([a])] };
    const copy = mkTurn(5, { role: "assistant", items: [tool("one") as never] });
    expect(mergeTurns(prev, { total: 6, captureGen: "g2", turns: [copy] }).windows[0].turns[0]).toBe(a);
    const nested = mkTurn(5, { role: "assistant", items: [tool("two") as never] });
    expect(mergeTurns(prev, { total: 6, captureGen: "g2", turns: [nested] }).windows[0].turns[0]).toBe(nested);
    const lines = mkTurn(5, { role: "assistant", items: [tool("one") as never], raw_lines: [5, 6] });
    expect(mergeTurns(prev, { total: 6, captureGen: "g2", turns: [lines] }).windows[0].turns[0]).toBe(lines);
  });

  it("addWindow (an older page, load-all) also keeps held identities", () => {
    const prev = heldValue();
    const again = range(5, 9);
    const v = addWindow(prev, again, { from: 5 });
    const held9 = prev.windows[0].turns.find((t) => t.ordinal === 9);
    expect(v.windows[0].turns.find((t) => t.ordinal === 9)).toBe(held9);
  });

  it("continuesHeld: ids that agree on an overlap continue it; no overlap or a differing id does not", () => {
    const prev = heldValue();
    expect(continuesHeld(prev, range(8, 11))).toBe(true);
    expect(continuesHeld(prev, range(10, 12))).toBe(false);
    expect(continuesHeld(prev, [mkTurn(9, { id: "t-other" })])).toBe(false);
  });
});

describe("lean turns (TURNSLIM)", () => {
  const tool = (result: Record<string, unknown> | null, extra: Record<string, unknown> = {}) => ({
    item: "ToolCall",
    name: "Read",
    kind: "file",
    headline: "a.ts",
    input_view: { kind: "Small", pretty: "{}" },
    result,
    unpaired: false,
    path_for_link: null,
    ...extra,
  });
  const full = (raw: string) => mkTurn(5, { role: "assistant", items: [tool({ preview: "p", is_error: false, raw }) as never] });
  // A lean turn: no raw_lines, no input_view.
  const lean = (result: Record<string, unknown>) => {
    const t = mkTurn(5, { role: "assistant", items: [tool(result) as never] }) as unknown as Record<string, unknown>;
    delete t.raw_lines;
    const items = t.items as Array<Record<string, unknown>>;
    delete items[0].input_view;
    return t as never;
  };

  it("sameTurn ignores an absent raw_lines and an absent input_view", () => {
    const h = full("body");
    expect(sameTurn(h, lean({ preview: "p", is_error: false, raw: "body" }))).toBe(true);
    expect(sameTurn(lean({ preview: "p", is_error: false, raw: "body" }), h)).toBe(true);
    // A real difference is still a difference.
    expect(sameTurn(h, lean({ preview: "q", is_error: false, raw: "body" }))).toBe(false);
    expect(sameTurn(h, lean({ preview: "p", is_error: false, raw: "other" }))).toBe(false);
  });

  it("a lean stub for the held full body is the same turn; a held stub never equals a full body", () => {
    const stub = lean({ preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 4 });
    expect(sameTurn(full("body"), stub)).toBe(true);
    expect(sameTurn(full("bodyy"), stub)).toBe(false);
    expect(sameTurn(stub, full("body"))).toBe(false);
    expect(sameTurn(stub, stub)).toBe(true);
  });

  it("a refetch keeps the held FULL turn when the lean one is a stub of it, and a full read replaces a held stub", () => {
    const prev: ConvTurnsValue = { total: 6, captureGen: "g1", windows: [windowOf([full("body")])] };
    const stub = lean({ preview: "p", is_error: false, raw: "", raw_truncated: true, raw_bytes: 4 });
    const kept = mergeTurns(prev, { total: 6, captureGen: "g2", turns: [stub] });
    expect(kept.windows[0].turns[0]).toBe(prev.windows[0].turns[0]);
    const heldStub: ConvTurnsValue = { total: 6, captureGen: "g1", windows: [windowOf([stub])] };
    const fresh = full("body");
    expect(addWindow(heldStub, [fresh], { from: 5, to: 5 }).windows[0].turns[0]).toBe(fresh);
  });
});
