// WAYS-LEFT - which turns were left behind, by whom it is said, and how they are drawn. Synthetic turns only.

import { describe, expect, it } from "vitest";
import type { TailResult } from "../../api/convTail";
import type { Turn } from "../../api/generated/Turn";
import { leftIds, leftLines, leftRuns, leftText, sameLeft } from "./leftBehind";
import { mkTurn } from "./convTurnsFixture.testutil";

const turns = (...ns: number[]): Turn[] => ns.map((n) => mkTurn(n, { role: n % 2 === 1 ? "human" : "assistant" }));
const id = (n: number): string => mkTurn(n).id;
const left = (...ns: number[]) => ({ ids: ns.map(id), notes: [] });
const tail = (over: Partial<TailResult>): TailResult => ({
  available: true,
  sessionId: "s",
  turns: [],
  captureNewestTurnId: null,
  nextFrom: 0,
  size: 0,
  gap: false,
  asOfUnix: 0,
  requestedAfter: null,
  ...over,
});

describe("which turns were left behind", () => {
  const captured = turns(1, 2, 3, 4);
  const all = turns(1, 2, 3, 4, 5, 6);

  it("nothing said, nothing left", () => {
    expect(leftIds(all, captured, undefined, undefined, "s").size).toBe(0);
    expect(leftIds(all, captured, undefined, tail({}), "s").size).toBe(0);
  });

  it("the live tail says it of captured turns before the next capture does", () => {
    const said = tail({ requestedAfter: id(4), left: [id(3), id(4)], judgedFrom: id(1) });
    expect([...leftIds(all, captured, undefined, said, "s")]).toEqual([id(3), id(4)]);
    // Of another session, or of nothing at all.
    expect(leftIds(all, captured, undefined, { ...said, sessionId: "other" }, "s").size).toBe(0);
  });

  it("a branch the person went back to is part of the conversation again", () => {
    // The capture said that 1 and 2 were left; the tail is newer and says 3 and 4 are.
    const said = tail({ requestedAfter: id(4), left: [id(3), id(4)], judgedFrom: id(1) });
    expect([...leftIds(all, captured, left(1, 2), said, "s")]).toEqual([id(3), id(4)]);
    // Nothing is left any more.
    const none = tail({ requestedAfter: id(4), judgedFrom: id(1) });
    expect(leftIds(all, captured, left(1, 2), { ...none, left: [] }, "s").size).toBe(0);
  });

  it("before the daemon's window the capture still speaks", () => {
    const said = tail({ requestedAfter: id(4), left: [id(4)], judgedFrom: id(3) });
    expect([...leftIds(all, captured, left(1, 3), said, "s")]).toEqual([id(1), id(4)]);
  });

  it("an answer from before this capture speaks for its own turns only", () => {
    const said = tail({ requestedAfter: id(2), left: [id(2), id(5)], judgedFrom: id(1) });
    expect([...leftIds(all, captured, left(3), said, "s")]).toEqual([id(3), id(5)]);
  });
});

describe("the runs and their lines", () => {
  const all = turns(1, 2, 3, 4, 5, 6);
  const ids = new Set([id(3), id(4)]);

  it("a run knows its messages, its note and the turn after it", () => {
    const held = { ids: [...ids], notes: [{ turn_id: id(4), text: "It did not work." }] };
    const runs = leftRuns(all, ids, held, true);
    expect(runs).toEqual([{ ids: [id(3), id(4)], next: id(5), note: "It did not work.", more: false }]);
    expect(leftText(runs[0])).toBe("Here the conversation went back. 2 messages were left behind.");
    expect(leftText({ ...runs[0], ids: [id(3)] })).toBe("Here the conversation went back. 1 message was left behind.");
  });

  it("a run cut off by what is not loaded does not give a wrong number", () => {
    const [run] = leftRuns(turns(3, 4, 5), ids, undefined, true);
    expect(leftText(run)).toBe("Here the conversation went back. At least 2 messages were left behind.");
    expect(leftRuns(turns(3, 4, 5), ids, undefined, false)[0].more).toBe(false);
  });

  it("folded, the line stands before the turn after them; open, before their first; with none after, at the end", () => {
    const runs = leftRuns(all, ids, undefined, false);
    const folded = leftLines(runs, ids, new Set())!;
    expect([...folded.before.keys()]).toEqual([id(5)]);
    const open = leftLines(runs, ids, new Set([id(4)]))!;
    expect([...open.before.keys()]).toEqual([id(3)]);
    expect(open.before.get(id(3))!.key).toBe(folded.before.get(id(5))!.key);
    const last = leftLines(leftRuns(turns(1, 2, 3, 4), ids, undefined, false), ids, new Set())!;
    expect(last.before.size).toBe(0);
    expect(last.end?.open).toBe(false);
    expect(leftLines([], new Set(), new Set())).toBeNull();
  });

  it("two that draw the same are the same", () => {
    const make = (open: ReadonlySet<string>) => leftLines(leftRuns(all, ids, undefined, false), new Set(ids), open);
    expect(sameLeft(make(new Set()), make(new Set()))).toBe(true);
    expect(sameLeft(make(new Set()), make(new Set([id(3)])))).toBe(false);
    expect(sameLeft(null, make(new Set()))).toBe(false);
  });

  it("a subagent's turn is no message and does not end a run", () => {
    const mixed = [...turns(1, 2, 3), { ...mkTurn(9), sidechain: true }, ...turns(4, 5)];
    expect(leftRuns(mixed, ids, undefined, false)[0].ids).toEqual([id(3), id(4)]);
  });
});
