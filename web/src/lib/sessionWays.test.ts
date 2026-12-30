// The words for sessions that belong together, and what is drawn of them.
import { describe, expect, it } from "vitest";
import type { WayPoint } from "../api/generated/WayPoint";
import {
  dividerWords,
  familyCount,
  foldFamilies,
  foundWords,
  madeBy,
  originWords,
  partsWords,
  rowCount,
  sameWayLines,
  sharedWords,
  switchedWords,
  wayFact,
  wayLines,
  waysCount,
} from "./sessionWays";
import { mkWay, ORIGIN_WORDS } from "./sessionWays.testutil";

const at = (turn_id: string | undefined, over: Partial<WayPoint> = {}): WayPoint => ({
  ...(turn_id === undefined ? {} : { turn_id }),
  origin: false,
  way: mkWay(),
  ...over,
});

describe("where a session came from", () => {
  it("has one sentence for each kind of link", () => {
    expect(originWords(mkWay())).toBe(ORIGIN_WORDS);
    expect(originWords(mkWay({ kind: "back" }))).toBe("Went back to before message 12");
    expect(originWords(mkWay({ kind: "continued" }))).toBe('Goes on from "Reader fonts"');
    expect(originWords(mkWay({ kind: "handover" }))).toBe("Handed over from Claude Code");
    expect(originWords(mkWay({ kind: "handover", harness: "omp" }))).toBe("Handed over from omp");
    expect(originWords(mkWay({ kind: "part" }))).toBe('Next part of "Reader fonts"');
    expect(originWords(mkWay({ kind: "started" }))).toBe('Started from "Reader fonts"');
    expect(originWords(mkWay({ kind: "question" }))).toBe('Side question of "Reader fonts"');
    expect(originWords(mkWay({ kind: "same" }))).toBe('Same beginning as "Reader fonts"');
  });

  it("guesses nothing: no point, not saved, no longer saved", () => {
    expect(originWords(mkWay({ left_at: {} }))).toBe('Another way of "Reader fonts", point not known');
    expect(originWords(mkWay({ kind: "back", left_at: {} }))).toBe("Went back, point not known");
    expect(originWords(mkWay({ captured: false, term: "t1", title: undefined }))).toBe("Another way, from message 12, not saved yet");
    expect(originWords(mkWay({ captured: false }))).toBe(`${ORIGIN_WORDS}. The other way is no longer saved`);
  });

  it("one that kb only found is never told as the reader's own act", () => {
    const now = new Date(2026, 4, 9, 15, 0).getTime();
    const made = new Date(2026, 4, 9, 14, 5).getTime() / 1000;
    expect(madeBy(mkWay({ at_unix: made }), "omp", now)).toMatch(/^Made by you, today /);
    expect(madeBy(mkWay({ by: "tool", at_unix: made }), "omp", now)).toBe("Made by omp's own command.");
    expect(madeBy(mkWay({ by: "unknown" }), "omp", now)).toBeNull();
  });

  it("says what is shared, and what a tool did in its own terminal", () => {
    expect(sharedWords({ session_id: "s", title: "Reader fonts", answers: 87 })).toBe('Includes 87 answers shared with "Reader fonts".');
    expect(sharedWords({ session_id: "s", answers: 1 })).toBe("Includes 1 answer shared with another session.");
    expect(switchedWords(mkWay())).toBe("This is now another way. The first one is here.");
    expect(switchedWords(mkWay({ kind: "same" }))).not.toContain("first");
  });
});

describe("a row", () => {
  it("the first way says how many there are, the others say where they came from", () => {
    expect([waysCount(undefined), waysCount(1), waysCount(2)]).toEqual([null, null, "2 ways"]);
    expect(rowCount({ way_count: 2 })).toBe("2 ways");
    expect(rowCount({ way_count: 2, origin: mkWay() })).toBeNull();
    expect(wayFact({ way_count: 2, origin: mkWay() }, false)).toBe(ORIGIN_WORDS);
    expect(wayFact({ way_count: 2, origin: mkWay() }, true)).toBe("parts at message 12");
    expect(wayFact({ way_count: 2 }, true)).toBeNull();
    expect(partsWords(mkWay({ left_at: {} }))).toBe("point not known");
    expect(partsWords(mkWay({ kind: "handover" }))).toBeNull();
    expect(foundWords({})).toBe("The first way");
  });

  it("the sessions of one conversation are one, at the place of the first listed", () => {
    const rows = [{ id: "b", family: "a", way_count: 2 }, { id: "x" }, { id: "a", family: "a", way_count: 2 }];
    const folded = foldFamilies(rows);
    expect(folded.map((f) => f.all.map((r) => r.id))).toEqual([["b", "a"], ["x"]]);
    expect(familyCount(folded[0])).toBe("2 ways");
    expect(familyCount({ head: {}, all: [{}, {}] })).toBe("2 sessions");
  });
});

describe("the lines of a conversation", () => {
  const turns = ["t0", "t1", "t2", "t3"];
  const all = new Set(turns);

  it("says both sides, the end of an earlier way, and a side that is not there", () => {
    expect(dividerWords(at("t1", { way: mkWay({ title: "Reader fonts, way 2" }) }))).toBe('Another way starts here: "Reader fonts, way 2"');
    expect(dividerWords(at("t1", { origin: true }))).toBe('Up to here it is the same as "Reader fonts"');
    expect(dividerWords(at(undefined, { way: mkWay({ kind: "back" }) }))).toBe("The terminal went on from before message 12.");
    // The person returned to it and wrote on: that is not where it ended.
    expect(dividerWords(at("t1", { way: mkWay({ kind: "back", title: "Way 2" }) }))).toBe('Another way starts here: "Way 2"');
    expect(dividerWords(at("t1", { way: mkWay({ title: undefined, captured: false, term: "t" }) }))).toBe("Another way starts here, not saved yet");
    expect(dividerWords(at("t1", { origin: true, way: mkWay({ captured: false }) }))).toBe(
      'Up to here it is the same as "Reader fonts". The other way is no longer saved',
    );
  });

  it("a conversation that kb took back says so of its own terminal, and no more than is known", () => {
    const back = (o: Parameters<typeof mkWay>[0]): string => dividerWords(at("t1", { origin: true, way: mkWay({ kind: "back", ...o }) }));
    expect(back({})).toBe("This terminal went back to before message 12.");
    expect(back({ left_at: {} })).toBe("This terminal went back to an earlier message.");
    expect(back({ captured: false })).toBe("This terminal went back to before message 12. The other way is no longer saved");
    // Another program did that by itself.
    expect(back({ by: "tool" })).toBe('Up to here it is the same as "Reader fonts"');
  });

  it("stand after their turn; several of one place are one line", () => {
    const lines = wayLines([at("t1"), at("t1"), at("t2")], turns, all);
    expect([...(lines?.before.keys() ?? [])]).toEqual(["t2", "t3"]);
    expect(lines?.before.get("t2")?.points).toHaveLength(2);
    expect(lines?.end).toEqual([]);
  });

  it("stand after folded turns, at the end after the last one, and nowhere while their turn is not loaded", () => {
    expect([...(wayLines([at("t1")], turns, new Set(["t0", "t1", "t3"]))?.before.keys() ?? [])]).toEqual(["t3"]);
    expect(wayLines([at("t3")], turns, all)?.end).toHaveLength(1);
    expect(wayLines([at("older")], turns, all)).toBeNull();
    expect(wayLines([], turns, all)).toBeNull();
  });

  it("of two steps back only the newest is where the terminal went on", () => {
    const back = (at_unix: number) => at(undefined, { way: mkWay({ kind: "back", at_unix }) });
    const end = wayLines([back(5), back(9), back(7)], turns, all)?.end ?? [];
    expect(end.map((l) => l.points.map((p) => p.way.at_unix))).toEqual([[9]]);
  });

  it("the same answer read again is the same lines", () => {
    const one = wayLines([at("t1")], turns, all);
    expect(sameWayLines(one, wayLines([at("t1")], turns, all))).toBe(true);
    expect(sameWayLines(one, wayLines([at("t2")], turns, all))).toBe(false);
    expect(sameWayLines(one, null)).toBe(false);
  });
});
