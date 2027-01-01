import { describe, expect, it } from "vitest";
import { NONE_VIEWED, fold, holdStale, transitions, type AttnEvent, type AttnRow } from "./derive";

/** What one change says, as the host folds it. */
const said = (...args: Parameters<typeof transitions>): AttnEvent[] => fold(transitions(...args));

const row = (termId: string, p: Partial<AttnRow> = {}): AttnRow => ({
  termId,
  sid: `s-${termId}`,
  state: "working",
  blocked: false,
  agents: false,
  ended: false,
  title: `T-${termId}`,
  project: "proj",
  ...p,
});
const kinds = (r: AttnEvent[]) => r.map((e) => e.kind);

describe("what one change says", () => {
  it("first snapshot (null baseline) emits nothing, even for blocked rows", () => {
    expect(said(null, [row("a", { blocked: true })], NONE_VIEWED)).toEqual([]);
  });
  it("became blocked -> one asks", () => {
    const r = said([row("a")], [row("a", { blocked: true })], NONE_VIEWED);
    expect(r).toEqual([{ kind: "asks", termId: "a", title: "T-a", project: "proj" }]);
  });
  it("blocked in both snapshots -> no duplicate", () => {
    const b = row("a", { blocked: true });
    expect(said([b], [b], NONE_VIEWED)).toEqual([]);
  });
  it("another question while one is open -> one asks; the same one said again -> none", () => {
    const first = row("a", { blocked: true, askedAt: 100, asked: 100 });
    const second = row("a", { blocked: true, askedAt: 160, asked: 160 });
    expect(kinds(said([first], [second], NONE_VIEWED))).toEqual(["asks"]);
    expect(kinds(said([second], [second], NONE_VIEWED))).toEqual([]);
    expect(kinds(said([second], [{ ...first, asked: 160 }], NONE_VIEWED))).toEqual([]);
    // A daemon that does not say when: nothing is made up.
    expect(kinds(said([row("a", { blocked: true })], [second], NONE_VIEWED))).toEqual([]);
  });
  it("a turn that a person stopped did not finish", () => {
    expect(kinds(said([row("a")], [row("a", { state: "waiting", stopped: true })], NONE_VIEWED))).toEqual([]);
  });
  it("working -> waiting -> one finished; stalled -> finished too", () => {
    expect(kinds(said([row("a")], [row("a", { state: "waiting" })], NONE_VIEWED))).toEqual(["finished"]);
    expect(
      kinds(said([row("a", { state: "stalled" })], [row("a", { state: "finished" })], NONE_VIEWED)),
    ).toEqual(["finished"]);
  });
  it("no finished while background agents work; the next end without them is one", () => {
    const waits = row("a", { state: "waiting", agents: true });
    const done = row("a", { state: "waiting" });
    expect(kinds(said([row("a")], [waits], NONE_VIEWED))).toEqual([]);
    expect(kinds(said([waits], [waits], NONE_VIEWED))).toEqual([]);
    // The turn that heard from them was too short to be seen, or the hour is up.
    expect(kinds(said([waits], [done], NONE_VIEWED))).toEqual(["finished"]);
    expect(kinds(said([done], [done], NONE_VIEWED))).toEqual([]);
    expect(kinds(said([waits], [row("a")], NONE_VIEWED))).toEqual([]);
  });
  it("a question is told at once, background agents or not", () => {
    const r = said([row("a", { agents: true })], [row("a", { agents: true, blocked: true })], NONE_VIEWED);
    expect(kinds(r)).toEqual(["asks"]);
  });
  it("the viewed terminal never notifies", () => {
    const r = said(
      [row("a"), row("b")],
      [row("a", { blocked: true }), row("b", { state: "waiting" })],
      new Set(["a"]),
    );
    expect(r.map((e) => (e.kind === "summary" ? "" : e.termId))).toEqual(["b"]);
  });
  it("two terminals on screen: neither notifies, a third does", () => {
    const r = said(
      [row("a"), row("b"), row("c")],
      [row("a", { blocked: true }), row("b", { state: "waiting" }), row("c", { blocked: true })],
      new Set(["a", "b"]),
    );
    expect(r.map((e) => (e.kind === "summary" ? "" : e.termId))).toEqual(["c"]);
  });
  it("ended rows emit nothing", () => {
    expect(said([row("a")], [row("a", { blocked: true, ended: true })], NONE_VIEWED)).toEqual([]);
    expect(
      said([row("a", { ended: true })], [row("a", { blocked: true })], NONE_VIEWED),
    ).toEqual([]);
  });
  it("a row that appears already waiting or blocked is baseline only", () => {
    expect(said([], [row("a", { state: "waiting" }), row("b", { blocked: true })], NONE_VIEWED)).toEqual([]);
  });
  it("unbound (sid null) rows emit nothing", () => {
    expect(said([row("a", { sid: null })], [row("a", { sid: null, blocked: true })], NONE_VIEWED)).toEqual([]);
    expect(said([row("a", { state: null })], [row("a", { state: "waiting" })], NONE_VIEWED)).toEqual([]);
  });
  it("a reset baseline after events emits nothing", () => {
    const next = [row("a", { blocked: true })];
    expect(said([row("a")], next, NONE_VIEWED)).toHaveLength(1);
    expect(said(null, next, NONE_VIEWED)).toEqual([]);
  });
  it("blocked -> waiting without a working state emits nothing", () => {
    const r = said([row("a", { blocked: true, state: "waiting" })], [row("a", { state: "waiting" })], NONE_VIEWED);
    expect(r).toEqual([]);
  });
  it("exactly 3 stay individual, asks first then by id", () => {
    const prev = [row("c"), row("a"), row("b")];
    const next = [row("c", { blocked: true }), row("a", { state: "waiting" }), row("b", { state: "waiting" })];
    const r = said(prev, next, NONE_VIEWED);
    expect(r.map((e) => (e.kind === "summary" ? "s" : `${e.kind}:${e.termId}`))).toEqual([
      "asks:c",
      "finished:a",
      "finished:b",
    ]);
  });
  it("4 events coalesce into one summary with counts", () => {
    const ids = ["a", "b", "c", "d"];
    const prev = ids.map((i) => row(i));
    const next = ids.map((i) => (i < "c" ? row(i, { blocked: true }) : row(i, { state: "waiting" })));
    expect(said(prev, next, NONE_VIEWED)).toEqual([
      { kind: "summary", count: 4, asks: 2, finished: 2 },
    ]);
  });
  // NOTIFYWIRE: an unbound terminal has no live-status row, so only its dead pane is a signal.
  it("unbound row alive -> pane dead gives exactly one finished, titled from the term row", () => {
    const r = said(
      [row("a", { sid: null, state: null })],
      [row("a", { sid: null, state: null, ended: true, title: "starting…", project: "proj" })],
      NONE_VIEWED,
    );
    expect(r).toEqual([{ kind: "finished", termId: "a", title: "starting…", project: "proj" }]);
  });
  it("unbound dead in both snapshots, or the viewed one, stays silent", () => {
    const dead = row("a", { sid: null, state: null, ended: true });
    expect(said([dead], [dead], NONE_VIEWED)).toEqual([]);
    expect(said([row("a", { sid: null, state: null })], [dead], new Set(["a"]))).toEqual([]);
  });
  it("unbound blocked or working->waiting gives none (the documented limit)", () => {
    expect(said([row("a", { sid: null })], [row("a", { sid: null, blocked: true })], NONE_VIEWED)).toEqual([]);
    expect(said([row("a", { sid: null })], [row("a", { sid: null, state: "waiting" })], NONE_VIEWED)).toEqual([]);
  });
});

// A holder is stale after ONE missed probe and may answer the next read: a stale read is not news.
describe("holdStale", () => {
  const STALE_A: ReadonlySet<string> = new Set(["a"]);
  /** Feed the reads in order, as the host does; `stale[i]` names the terminals stale in read i. */
  function replay(reads: AttnRow[][], stale: ReadonlySet<string>[]): string[][] {
    let prev: readonly AttnRow[] | null = null;
    return reads.map((read, i) => {
      const held = holdStale(prev, read, stale[i] ?? new Set());
      const out = said(prev, held, NONE_VIEWED).map((e) => (e.kind === "summary" ? "summary" : `${e.kind}:${e.termId}`));
      prev = held;
      return out;
    });
  }

  it("with nothing stale the read is the snapshot, untouched", () => {
    const read = [row("a"), row("b")];
    expect(holdStale([row("a")], read, new Set())).toBe(read);
  });

  it("a stale terminal stands in as the row it was; one never seen is left out", () => {
    const was = row("a", { state: "waiting" });
    const held = holdStale([was, row("b")], [row("a", { blocked: true }), row("b"), row("new")], new Set(["a", "new"]));
    expect(held).toHaveLength(2);
    expect(held[0]).toBe(was);
    expect(held[1].termId).toBe("b");
    expect(holdStale(null, [row("a")], STALE_A)).toEqual([]);
  });

  it("working, then a stale read that is blocked, then alive and blocked: one ask, at the read that answers", () => {
    const blocked = row("a", { blocked: true });
    expect(replay([[row("a")], [blocked], [blocked], [blocked]], [new Set(), STALE_A])).toEqual([[], [], ["asks:a"], []]);
  });

  it("an ask already raised is not raised again after a stale read", () => {
    const blocked = row("a", { blocked: true });
    expect(replay([[row("a")], [blocked], [blocked], [blocked]], [new Set(), new Set(), STALE_A])).toEqual([[], ["asks:a"], [], []]);
  });

  it("stale for many reads, then alive and unchanged: nothing", () => {
    const a = row("a");
    expect(replay([[a], [a], [a], [a], [a]], [new Set(), STALE_A, STALE_A, STALE_A])).toEqual([[], [], [], [], []]);
  });

  it("a turn that ended across the stale reads is one finished when the terminal answers", () => {
    const waiting = row("a", { state: "waiting" });
    expect(replay([[row("a")], [waiting], [waiting], [waiting]], [new Set(), STALE_A, STALE_A])).toEqual([[], [], [], ["finished:a"]]);
  });

  it("an unbound terminal: stale is silent, then its dead pane is one finished", () => {
    const alive = row("a", { sid: null, state: null });
    const dead = row("a", { sid: null, state: null, ended: true });
    expect(replay([[alive], [alive], [dead], [dead]], [new Set(), STALE_A])).toEqual([[], [], ["finished:a"], []]);
  });
});
