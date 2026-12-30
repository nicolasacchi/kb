// WAYS-BUTTON - what the sheet and the line say, and which turns stay on the page after going back.
import { describe, expect, it } from "vitest";
import type { TermWayWhy } from "../../api/generated/TermWayWhy";
import { mkWay } from "../../lib/sessionWays.testutil";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { mkNo, mkPlan, mkStep, REASONS } from "./ways.testutil";
import {
  cutBefore,
  earlierWay,
  firstLine,
  idInCopy,
  IN_A_TURN,
  isMine,
  joinCopy,
  leftBefore,
  leftInCopy,
  LOOKING,
  moreView,
  NOT_READ,
  OMP_NO_FILES,
  picturesWords,
  REWIND,
  REWIND_IN_WAY,
  sheetView,
  startLine,
  STAYS,
  WORKS_NOW,
  type Pressed,
} from "./waysModel";

describe("the sheet", () => {
  it("counts the messages of the person, the chosen one said by itself", () => {
    expect(sheetView(mkPlan({ after: 3 }), true).back?.second).toBe("This message and your 3 after it stay in the earlier way.");
    expect(sheetView(mkPlan({ after: 0 }), true).back?.second).toBe("This message stays in the earlier way.");
    expect(sheetView(mkPlan(), true).back?.second).toBe("This message and what came after it stay in the earlier way.");
  });

  it.each(Object.keys(REASONS) as TermWayWhy[])("greys the one that is not possible, with the one reason: %s", (why) => {
    const v = sheetView(mkPlan({ after: 2, no_back: mkNo(why) }), true);
    expect(v.back).toEqual({ says: "This terminal starts again just before this message.", second: REASONS[why], off: true });
    expect(v.way).toEqual({ says: "Opens a new terminal that starts just before this message.", second: STAYS, off: false });
    expect(sheetView(mkPlan({ no_way: mkNo(why) }), true).way).toMatchObject({ second: REASONS[why], off: true });
  });

  it("has both actions, not possible, while it reads and when it could not read", () => {
    expect(sheetView(undefined, true)).toMatchObject({ way: { second: LOOKING, off: true }, back: { second: LOOKING, off: true } });
    expect(sheetView(null, true)).toMatchObject({ way: { second: NOT_READ, off: true }, back: { second: NOT_READ, off: true } });
  });

  it("at the end of the conversation there is nothing to go back to", () => {
    const v = sheetView(mkPlan(), false);
    expect(v.back).toBeNull();
    expect(v.way.says).toBe("Opens a new terminal that goes on from here.");
  });

  it("before the first message a new session begins", () => {
    const v = sheetView(mkPlan({ first: true, no_back: mkNo("first") }), true);
    expect(v.way.says).toBe("Opens a new terminal with a new session, in the same folder.");
    expect(v.back?.second).toBe(REASONS.first);
  });

  it("says what is true of this message only", () => {
    expect(sheetView(mkPlan(), true).notes).toEqual([]);
    expect(sheetView(mkPlan({ works: true, in_a_turn: true, pictures: 2 }), true).notes).toEqual([WORKS_NOW, IN_A_TURN, picturesWords(2)]);
    // Nothing can be opened, so there is nothing to wait with.
    expect(sheetView(mkPlan({ works: true, no_way: mkNo("too-old") }), true).notes).toEqual([]);
  });
});

describe("behind More", () => {
  it("names the files kb knows of, and never says that there are none", () => {
    expect(moreView(mkPlan({ changed_files: ["a.rs"] }), "claude", false).files).toEqual({ says: "At least 1 file was changed after this message:", names: ["a.rs"] });
    expect(moreView(mkPlan({ changed_files: ["a.rs", "b.rs"] }), "claude", false).files?.says).toBe("At least 2 files were changed after this message:");
    const none = moreView(mkPlan(), "claude", false);
    expect(none.files).toBeNull();
    expect(none.says[0]).toBe("kb knows of no file changed after this message.");
  });

  it("says nothing of the files before kb looked, or when it could not", () => {
    for (const plan of [undefined, null]) expect(moreView(plan, "omp", false).says.some((s) => s.includes("changed"))).toBe(false);
  });

  it("each tool says what it can put back", () => {
    expect(moreView(mkPlan(), "claude", false).says).toContain(REWIND);
    expect(moreView(mkPlan(), "claude", false).says).not.toContain(REWIND_IN_WAY);
    expect(moreView(mkPlan(), "claude", true).says).toContain(REWIND_IN_WAY);
    const omp = moreView(mkPlan(), "omp", true).says;
    expect(omp).toContain(OMP_NO_FILES);
    expect(omp.some((s) => s.includes("/rewind"))).toBe(false);
  });
});

describe("the line after an act", () => {
  const mine: Pressed = { request: "r-1", act: "back", from: "s-first", turnId: "t-7", n: 12, name: "Reader fonts", at: 1_000 };
  const NOW = 1_010_000;

  it("after going back it offers the message and the earlier way", () => {
    expect(startLine(mkStep({ turn_id: "t-7" }), mine, undefined, false, NOW)).toEqual({ says: "You went back to before message 12.", put: true, back: true, warns: false });
  });

  it("while it is under way it offers nothing", () => {
    expect(startLine(mkStep({ state: "planned" }), mine, undefined, false, NOW)).toEqual({ says: "Going back to before message 12.", put: false, back: false, warns: false });
  });

  it("another device says the same from what the daemon knows", () => {
    const origin = mkWay({ kind: "back", left_at: { n: 12 } });
    expect(startLine(mkStep({ turn_id: "t-7" }), null, origin, false, NOW)?.says).toBe("You went back to before message 12.");
    expect(startLine(mkStep(), null, undefined, false, NOW)?.says).toBe("You went back to an earlier message.");
  });

  it("another way says where it starts; one from the end has no message to put back", () => {
    const way = mkStep({ act: "way", turn_id: "t-7" });
    expect(startLine(way, { ...mine, act: "way" }, undefined, false, NOW)).toEqual({ says: 'This starts just before message 12 of "Reader fonts".', put: true, back: false, warns: false });
    expect(startLine(mkStep({ act: "way" }), { request: "r-1", act: "way", from: "s-first", name: "Reader fonts", at: 1 }, undefined, false, NOW)).toEqual({
      says: 'This goes on from "Reader fonts".',
      put: false,
      back: false,
      warns: false,
    });
  });

  it("a new terminal takes no text before its session began: the program may ask something first", () => {
    for (const act of ["way", "back"] as const) expect(startLine(mkStep({ act, state: "planned", turn_id: "t-7" }), { ...mine, act }, undefined, false, NOW)?.put).toBe(false);
  });

  it("what only this browser remembers is not said: the daemon does not know of it any more", () => {
    expect(startLine(null, { ...mine, act: "way", n: 1 }, undefined, false, NOW)).toBeNull();
  });

  it("ends with the first message, seen here or by the daemon", () => {
    expect(startLine(mkStep({ fresh: false }), mine, undefined, false, NOW)).toBeNull();
    expect(startLine(mkStep(), mine, undefined, true, NOW)).toBeNull();
    expect(startLine(null, null, undefined, false, NOW)).toBeNull();
  });

  it("a return needs no line, and what went wrong is said for a while", () => {
    expect(startLine(mkStep({ act: "return" }), { ...mine, act: "return" }, undefined, false, NOW)).toBeNull();
    const failed = mkStep({ state: "failed", no: mkNo("other-session") });
    expect(startLine(failed, mine, undefined, false, NOW)).toEqual({ says: REASONS["other-session"], put: false, back: false, warns: true });
    expect(startLine(failed, mine, undefined, false, NOW + 700_000)).toBeNull();
  });

  it("only a way that kb took back can be switched to", () => {
    expect(earlierWay({ origin: mkWay({ kind: "back" }) })).toBe("s-first");
    expect(earlierWay({ origin: mkWay({ kind: "back", by: "tool" }) })).toBeUndefined();
    expect(earlierWay({ origin: mkWay({ kind: "way" }) })).toBeUndefined();
    expect(earlierWay(undefined)).toBeUndefined();
  });
});

describe("the turns that stay", () => {
  const ordinary = [0, 1, 2, 3].map((n) => mkTurn(n, { role: n % 2 === 0 ? "human" : "assistant" }));
  const COPY = "019f0000-abcd-7000-8000-000000000001";

  it("are those before the chosen message", () => {
    expect(cutBefore(ordinary, ordinary[2].id, "claude", COPY)?.map((t) => t.ordinal)).toEqual([0, 1]);
    expect(cutBefore(ordinary, "t-none", "claude", COPY)).toBeNull();
  });

  it("a copy of Claude Code keeps the ids, one of omp has its own", () => {
    expect(idInCopy("claude", "t-1234567890ab", COPY)).toBe("t-1234567890ab");
    expect(idInCopy("omp", "t-12345678ffff", COPY)).toBe("t-12345678abcd");
    const omp = [mkTurn(0, { id: "t-12345678ffff" }), mkTurn(1, { id: "t-22345678ffff" })];
    expect(cutBefore(omp, omp[1].id, "omp", COPY)?.map((t) => t.id)).toEqual(["t-12345678abcd"]);
    expect(leftInCopy({ ids: ["t-12345678ffff"], notes: [] }, "omp", COPY)?.ids).toEqual(["t-12345678abcd"]);
  });

  it("back to a message that was left behind: what stood before it there is part of the conversation again", () => {
    const left = { ids: ["a", "b", "c", "d"].map((x) => `t-${x}`), notes: [{ turn_id: "t-c", text: "why" }] };
    const before = [mkTurn(0, { id: "t-a" }), mkTurn(1, { id: "t-live" }), mkTurn(2, { id: "t-b" }), mkTurn(3, { id: "t-c" })];
    expect(leftBefore(left, before, "t-d")).toEqual({ ids: ["t-a", "t-d"], notes: [] });
    // Back to one that was not: all of it stays left behind.
    expect(leftBefore(left, before, "t-other")).toBe(left);
  });

  it("what the copy has itself follows, nothing twice", () => {
    const before = ordinary.slice(0, 2);
    const next = mkTurn(2, { id: "t-new" });
    expect(joinCopy(before, []).map((t) => t.id)).toEqual(before.map((t) => t.id));
    expect(joinCopy(before, [before[1], next]).map((t) => t.id)).toEqual([before[0].id, before[1].id, "t-new"]);
  });
});

it("a message is the person's when they wrote it", () => {
  expect(isMine(mkTurn(0))).toBe(true);
  expect(isMine(mkTurn(0, { role: "assistant" }))).toBe(false);
  expect(isMine(mkTurn(0, { sidechain: true }))).toBe(false);
  for (const text of ["<command-name>/clear</command-name>", "<local-command-stdout>x", "<bash-input>ls", "<task-notification>x", " ", "[Request interrupted by user]", "This session is being continued from a previous conversation that ran out"]) {
    expect(isMine(mkTurn(0, { items: [{ item: "Prose", text }] })), text).toBe(false);
  }
});

it("the first line of a message is the first with words", () => {
  expect(firstLine("\n  Make it blue \nand green")).toBe('"Make it blue"');
});
