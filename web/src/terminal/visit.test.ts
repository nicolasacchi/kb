// When a visit begins and ends and which looks leave a mark, as a table of what happens over time.

import { describe, expect, it } from "vitest";
import { BACK_MS, IDLE_MS, LOOK_MIN_MS, MARK_EVERY_MS, NOBODY, step, type LookedMark, type Presence, type Sight, type Visit } from "./visit";

/** At this second the page shows something else, or the operator does something. */
type Happening = readonly [second: number, what: Partial<Sight> | "input"];

const SHOW = { shown: true };
const HIDE = { shown: false };

/** Marks as "second" or "second turn", and the seconds the visits began at. Asked again when the rule wants it. */
function play(events: readonly Happening[], until: number): { marks: string[]; visits: number[] } {
  let sight: Sight = { shown: false, atEnd: true, turn: null, input: 0 };
  let presence: Presence = NOBODY;
  let wake: number | null = null;
  let stored: LookedMark | null = null;
  let visit: Visit | null = null;
  const marks: string[] = [];
  const visits: number[] = [];
  const ask = (now: number): void => {
    const r = step(presence, now, sight, () => stored);
    presence = r.presence;
    wake = r.wake;
    if (r.mark !== null) {
      stored = r.mark;
      marks.push(`${r.mark.at / 1000}${r.mark.turn === null ? "" : ` ${r.mark.turn}`}`);
    }
    if (presence.visit !== null && presence.visit !== visit) {
      visit = presence.visit;
      visits.push(visit.start / 1000);
    }
  };
  const pass = (to: number): void => {
    while (wake !== null && wake <= to) ask(wake);
  };
  for (const [second, what] of events) {
    const now = second * 1000;
    pass(now);
    sight = what === "input" ? { ...sight, input: now } : { ...sight, ...what };
    ask(now);
  }
  pass(until * 1000);
  return { marks, visits };
}

describe("visits and marks", () => {
  it("the times the table below is written for", () => {
    expect([IDLE_MS, BACK_MS, LOOK_MIN_MS, MARK_EVERY_MS]).toEqual([300_000, 60_000, 1_500, 10_000]);
  });

  it.each<[what: string, events: Happening[], until: number, marks: string[], visits: number[]]>([
    ["passing through is a visit and no look", [[0, SHOW], [1.4, HIDE]], 100, [], [0]],
    ["a look leaves a mark after a moment and when it ends", [[0, SHOW], [30, HIDE]], 100, ["1.5", "30"], [0]],
    ["scrolled up nothing is seen, and the visit goes on", [[0, SHOW], [5, { atEnd: false }], [20, { atEnd: true }]], 21, ["1.5", "5"], [0]],
    ["never at the end: no mark", [[0, { ...SHOW, atEnd: false }], [30, HIDE]], 100, [], [0]],
    ["a glance elsewhere: the same visit", [[0, SHOW], [10, HIDE], [69.9, SHOW]], 70, ["1.5", "10"], [0]],
    ["away for longer: the next one", [[0, SHOW], [10, HIDE], [70, SHOW]], 70, ["1.5", "10"], [0, 70]],
    ["two glances are not one long absence", [[0, SHOW], [10, HIDE], [60, SHOW], [61, HIDE], [110, SHOW]], 110, ["1.5", "10"], [0]],
    ["nobody there: the look ends when the idle time is over", [[0, SHOW]], 1000, ["1.5", "300"], [0]],
    ["the next key begins a new visit", [[0, SHOW], [400, "input"]], 402, ["1.5", "300", "401.5"], [0, 400]],
    ["a reader who sat still for a little longer goes on with theirs", [[0, SHOW], [350, "input"]], 351, ["1.5", "300"], [0]],
    ["keys, pointer and wheel keep them there", [[0, SHOW], [200, "input"], [400, "input"], [600, HIDE]], 900, ["1.5", "600"], [0]],
    ["leaving after the idle time changes nothing", [[0, SHOW], [500, HIDE]], 900, ["1.5", "300"], [0]],
    [
      "new turns are marked while they are followed, at most every ten seconds",
      [[0, { ...SHOW, turn: "a" }], [3, { turn: "b" }], [5, { turn: "c" }], [12, { turn: "d" }], [13, HIDE]],
      100,
      ["1.5 a", "11.5 c", "13 d"],
      [0],
    ],
    ["a turn that shows only as the look ends is not seen", [[0, { ...SHOW, turn: "a" }], [5, { atEnd: false, turn: "b" }]], 100, ["1.5 a", "5 a"], [0]],
  ])("%s", (_what, events, until, marks, visits) => {
    expect(play(events, until)).toEqual({ marks, visits });
  });

  it("a machine that slept finds out late: the look ended when the idle time was over", () => {
    const sight: Sight = { shown: true, atEnd: true, turn: "a", input: 0 };
    const { presence } = step(NOBODY, 0, sight, () => null);
    const late = step(presence, 8 * 3_600_000, { ...sight, turn: "z" }, () => null);
    expect(late.mark).toEqual({ at: IDLE_MS, turn: "a" });
    expect(late.presence).toMatchObject({ away: IDLE_MS, look: null });
  });

  it("a visit begins with the mark that is stored then, and keeps it", () => {
    const from = { at: 5, turn: "a" };
    const sight: Sight = { shown: true, atEnd: true, turn: "b", input: 100_000 };
    const first = step(NOBODY, 100_000, sight, () => from);
    expect(first.presence.visit).toEqual({ from, start: 100_000 });
    const later = step(first.presence, 102_000, sight, () => ({ at: 6, turn: "b" }));
    expect(later.presence.visit).toBe(first.presence.visit);
  });
});
