import { describe, expect, it } from "vitest";
import type { SessionRecallHit } from "../../../api/generated/SessionRecallHit";
import { givenGroups, givenSince } from "./givenGroups";

const row = (id: string, over: Partial<SessionRecallHit> = {}): SessionRecallHit => ({ kb: "mem", id, used: false, ...over });
const turn = (n: number, ...ids: string[]) => ids.map((id) => row(id, { turn_id: `t${n}`, recalled_at: 100 * n }));
const served = (at: number, ...ids: string[]) => ids.map((id) => row(id, { recalled_at: at }));
const ids = (rows: readonly SessionRecallHit[]) => rows.map((r) => r.id);

describe("givenGroups", () => {
  it("the last turn first, in the order it was given; a memory given twice stands once, at its newest place", () => {
    const g = givenGroups([...turn(1, "a", "b"), ...turn(2, "c", "a"), ...turn(3, "b", "d")]);
    expect(ids(g.last)).toEqual(["b", "d"]);
    expect(g.at).toBe(300);
    expect(ids(g.earlier)).toEqual(["a", "c"]);
  });
  it("what was served since the capture is the newest, by its second", () => {
    const g = givenGroups([...turn(1, "a", "b"), ...served(150, "c"), ...served(160, "d", "a")]);
    expect(ids(g.last)).toEqual(["d", "a"]);
    expect(g.at).toBe(160);
    expect(ids(g.earlier)).toEqual(["c", "b"]);
  });
  it("an old capture without times still has its last turn", () => {
    const g = givenGroups([row("a", { turn_id: "t1" }), row("b", { turn_id: "t2" }), row("c", { turn_id: "t2" })]);
    expect(ids(g.last)).toEqual(["b", "c"]);
    expect(g.at).toBeNull();
    expect(ids(g.earlier)).toEqual(["a"]);
  });
  it("named after any time it was given is named", () => {
    const g = givenGroups([...turn(1, "a").map((r) => ({ ...r, used: true })), ...turn(2, "a", "b")]);
    expect(g.last.map((r) => r.used)).toEqual([true, false]);
  });
  it("the same id in two corpora is two memories", () => {
    expect(givenGroups([row("a", { turn_id: "t" }), row("a", { turn_id: "t", kb: "other" })]).last).toHaveLength(2);
  });
  it("nothing", () => {
    expect(givenGroups([])).toEqual({ last: [], at: null, earlier: [] });
  });
});

describe("givenSince", () => {
  it("counts memories, also one that is given again", () => {
    const held = turn(1, "a", "b");
    expect(givenSince(held, [...held, ...served(150, "a", "c")])).toBe(2);
    expect(givenSince(held, held)).toBe(0);
  });
  it("a capture that takes the place of what was served is nothing new, whatever time it writes", () => {
    expect(givenSince(served(150, "a", "b"), turn(2, "a", "b"))).toBe(0);
  });
});
