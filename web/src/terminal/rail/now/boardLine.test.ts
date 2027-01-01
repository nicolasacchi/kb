import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { TermRow } from "../../../api/terms";
import { asksHere, badgeCount, describeAsker, nextNotes, nextRows, noteAge, notesOf, oneLine, suggests, takeLine, takeOf, waitingAsks, type AskHere } from "./boardLine";
import { SID, board, card, who } from "./boardRows.testkit";

const NOW = 1_700_000_000;
const HOUR = 3_600;
const ask = (seq: number, over: Parameters<typeof card>[2] = {}) => card(seq, "ask", { to: "you", waits_for_you: true, who: who({ session_id: SID }), ...over });
const term = (id: string, over: Partial<TermRow> = {}) => ({ id, harness: "claude", cwd: "/w/demo", pane_dead: false, stale: false, started_unix: 1, session_id: null, ...over }) as TermRow;

describe("suggests", () => {
  it.each([
    ["which page first? going with the short one — ok, or the long one?", true],
    ["Going with X — ok?", true],
    ["Free shipping from 50 euro, or from 80? Default: 50.", true],
    ["Do we round each line, or only the total?", false],
    ["Is the port open by default: yes or no?", false],
    ["It is on by default, shall I turn it off?", false],
    ["Why is going with the old one not ok?", false],
  ])("%s", (line, want) => expect(suggests(line)).toBe(want));
});

describe("waitingAsks", () => {
  it("takes the daemon's word: an agent's answer leaves the question, the oldest one in front", () => {
    const b = board({ ask: [ask(7, { age_secs: 10 }), ask(3, { age_secs: 90, answers: 1 }), ask(5, { waits_for_you: undefined, answers: 1 })] });
    expect(waitingAsks(b).map((c) => c.seq)).toEqual([3, 7]);
  });
  it("an older daemon says nothing: there one that nobody answered waits", () => {
    const old = { waits_for_you: undefined };
    const b = board({ ask: [ask(1, { ...old, answers: 0 }), ask(2, { ...old, answers: 1 }), ask(3, { ...old, to: "claude" })] });
    expect(waitingAsks(b).map((c) => c.seq)).toEqual([1]);
    expect(waitingAsks(undefined)).toEqual([]);
  });
});

describe("the number", () => {
  const other = ask(2, { who: who({ session_id: "s-other" }) });
  it.each([
    [[], false, 0],
    [[], true, 1],
    [[ask(1)], true, 1],
    [[ask(1)], false, 1],
    [[ask(1), ask(3)], true, 2],
    [[ask(1), other], true, 2],
    [[other], true, 2],
  ])("%# a session that waits and asks counts once", (waits, asks, want) => expect(badgeCount(waits, SID, asks)).toBe(want));
  it("without a verified session every question counts", () => expect(badgeCount([ask(1), other], undefined, false)).toBe(2));
});

describe("whose question", () => {
  const base = { sid: SID, elsewhere: new Set<string>(), terms: [term("t1", { session_id: SID })], termsOk: true, live: [] as LiveStatusRow[] };
  it("this terminal's own stands first; one of a session with a row beside it stands there", () => {
    const beside = ask(1, { who: who({ session_id: "s-beside" }) });
    const gone = ask(2, { who: who({ session_id: "s-gone" }) });
    const got = asksHere({ ...base, waits: [beside, gone, ask(3)], elsewhere: new Set(["s-beside"]) });
    expect(got.map((h) => [h.card.seq, h.from])).toEqual([[3, null], [2, "another agent"]]);
  });
  it("is matched by the whole id: the same four letters are somebody else, and a guessed session owns none", () => {
    const same = ask(1, { who: who({ session_id: SID.slice(0, 8), session_short: "8f2a" }) });
    expect(describeAsker(same, base).from).toBe("another agent");
    expect(describeAsker(ask(1), { ...base, sid: undefined, terms: [] }).from).toBe("another agent");
  });
  it("silent for hours is not ended while a terminal holds it, also a paused one; unknown terminals say nothing", () => {
    const quiet = ask(1, { author_ended: true });
    expect(describeAsker(quiet, base).ended).toBe(false);
    const ended = (reason: string) => term("t1", { stale: true, ended: { reason, at_unix: 1, resume: { resume_sid: SID } } as unknown as TermRow["ended"] });
    expect(describeAsker(quiet, { ...base, terms: [ended("paused_manual")] }).ended).toBe(false);
    expect(describeAsker(quiet, { ...base, terms: [ended("exited")] }).ended).toBe(true);
    expect(describeAsker(quiet, { ...base, terms: [] }).ended).toBe(true);
    expect(describeAsker(quiet, { ...base, terms: [], termsOk: false }).ended).toBe(false);
    expect(describeAsker(ask(1), { ...base, terms: [] }).ended).toBe(false);
  });
});

describe("nextRows", () => {
  const here = (c = ask(1)): AskHere => ({ card: c, from: null, ended: false });
  const describeOf = (c: AskHere["card"]): AskHere => here(c);
  const next = (rows: Parameters<typeof nextRows>[0], waits: AskHere["card"][], o: { drafted?: boolean; place?: boolean } = {}) =>
    nextRows(rows, waits.map(describeOf), waits, describeOf, () => o.drafted === true, o.place !== false);
  const [first] = next([], [ask(1)]);

  it("a new question waits while he is at work, then stands at the end", () => {
    expect(next([first], [ask(1), ask(2, { age_secs: 900 })], { place: false }).map((r) => r.card.seq)).toEqual([1]);
    expect(next([first], [ask(2, { age_secs: 900 }), ask(1)]).map((r) => r.card.seq)).toEqual([1, 2]);
  });
  it("an edited question keeps its row, and says that it changed only where an answer was begun", () => {
    const edited = ask(4, { was: 1, line: "another?" });
    expect(next([first], [edited])).toEqual([{ key: 1, card: edited, from: null, ended: false }]);
    expect(next([first], [edited], { drafted: true })[0]).toMatchObject({ key: 1, changed: true });
  });
  it("one that waits no more stays and says so; it is open again when it waits again", () => {
    const [shut] = next([first], []);
    expect(shut).toMatchObject({ key: 1, closed: true });
    expect(next([shut], [ask(1)])[0].closed).toBeUndefined();
  });
  it("what he sent, or is sending, is not touched", () => {
    const sent = { ...first, sent: { seq: 9, line: "x", kind: "answer" as const } };
    expect(next([sent], [])[0]).toBe(sent);
    const busy = { ...first, busy: true as const };
    expect(next([busy], [])[0]).toBe(busy);
  });
});

describe("what a session took", () => {
  const take = (over: Parameters<typeof card>[2] = {}) => card(3, "take", { line: "the total with two discounts", subject: "shop/order.ts", who: who({ session_id: SID }), ...over });
  it("the newest one of that session that is still held", () => {
    const takes = [take(), take({ seq: 8 }), take({ seq: 9, liveness: "expired" }), take({ seq: 10, who: who({ session_id: "s-2" }) })];
    expect(takeOf(takes, SID)?.seq).toBe(8);
    expect(takeOf(takes, null)).toBeUndefined();
  });
  it("says when, and after a day that it may be done", () => {
    const at = (age_secs: number) => takeLine(take({ age_secs }), NOW, NOW).text;
    expect(at(5)).toBe("Took just now: the total with two discounts");
    expect(at(23 * HOUR)).toBe("Took 23 h ago: the total with two discounts");
    expect(at(25 * HOUR)).toBe("Took 1 day ago, may be done: the total with two discounts");
    // The page's clock can stand up to 30 s before the reading.
    expect(takeLine(take({ age_secs: 240 }), NOW, NOW - 29).text).toContain("4 min ago");
    // The age counts on from the reading of the board.
    expect(takeLine(take({ age_secs: 0 }), NOW - 2 * HOUR, NOW).text).toContain("2 h ago");
  });
  it("taken twice: this row's own subject", () => {
    expect(takeLine(take({ contested: true }), NOW, NOW)).toEqual({ text: "Taken twice: shop/order.ts", tip: "shop/order.ts: the total with two discounts", twice: true });
  });
});

describe("notes", () => {
  const note = (seq: number, over: Parameters<typeof card>[2] = {}) => card(seq, "warn", { who: who({ origin: "human", harness: "spa", tag: "you" }), ...over });
  const typed = note(9, { who: who({ origin: "human", session_id: SID }) });
  it("his newest first, one written in a terminal in his name last, an agent's not at all", () => {
    expect(notesOf(board({ warn: [note(2), typed, card(5, "warn"), note(4)] })).map((c) => c.seq)).toEqual([4, 2, 9]);
  });
  it("asks from the seventh day on whether it is still needed", () => {
    const day = 24 * HOUR;
    expect(noteAge(note(1, { age_secs: 6 * day }), NOW, NOW)).toEqual({ text: "6 days ago", old: false });
    expect(noteAge(note(1, { age_secs: 7 * day }), NOW, NOW)).toEqual({ text: "7 days ago", old: true });
  });
  it("a removed one keeps its place, a new one stands in front, an edited one is the same row", () => {
    const rows = nextNotes([], [note(4), note(2)]);
    const later = nextNotes(rows, [note(7), note(6, { was: 2 })]);
    expect(later.map((r) => [r.key, r.card.seq, r.removed])).toEqual([[7, 7, false], [4, 4, true], [2, 6, false]]);
  });
});

it("a line has no line breaks and no spaces at its ends", () => expect(oneLine("  a\n b  ")).toBe("a b"));
