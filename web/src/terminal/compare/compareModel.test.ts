// Which part of a conversation is the answer to the question that was sent, and what a column counts as.

import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { joinHub, type HubRow } from "../hub/termHub";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { CLOCK_SLACK_MS, START_MS, answerTo, columnNames, isFinished, lastText, onItsWay, progressText, writtenText } from "./compareModel";

const AT = 1_000_000_000_000;
const says = (text: string): Item => ({ item: "Prose", text });
const ask = (n: number, text: string, at: number | null = null): Turn => mkTurn(n, { items: [says(text)], ts: at === null ? null : new Date(at).toISOString() });
const agent = (n: number, ...texts: string[]): Turn => mkTurn(n, { role: "assistant", items: texts.map(says) });
const read = (turns: Turn[], text = "which one?") => {
  const a = answerTo(turns, { text, at: AT });
  return { found: a.found, later: a.later, text: lastText(a.turns)?.text ?? null };
};
const rowOf = (term: Parameters<typeof mkTerm>[1], live?: Parameters<typeof mkLive>[1]): HubRow =>
  joinHub([mkTerm("a", term)], live === undefined ? [] : [mkLive("s-a", live)], { labels: {}, pins: new Set() })[0];

describe("answerTo", () => {
  it("takes the turn that began with the question, not the last one, and says that more came", () => {
    const turns = [ask(0, "before"), agent(1, "old"), ask(2, "which one?"), agent(3, "looking"), agent(4, "the first"), ask(5, "thanks"), agent(6, "welcome")];
    expect(read(turns)).toEqual({ found: true, later: true, text: "the first" });
    expect(read(turns.slice(0, 5))).toEqual({ found: true, later: false, text: "the first" });
  });

  it("compares the words, not the spaces and line ends around them", () => {
    expect(read([ask(0, "  which\r\none? \n"), agent(1, "this")], "which\none?").found).toBe(true);
    expect(read([ask(0, "which one? And why?"), agent(1, "this")]).found).toBe(false);
  });

  it("asked twice, the newest is meant; one with the same words from long before is not", () => {
    const old = ask(0, "which one?", AT - CLOCK_SLACK_MS - 1);
    expect(read([old, agent(1, "yesterday"), ask(2, "which one?", AT + 5), agent(3, "today")]).text).toBe("today");
    expect(read([old, agent(1, "yesterday")])).toEqual({ found: false, later: false, text: "yesterday" });
    // The two clocks need not agree to the second.
    expect(read([ask(0, "which one?", AT - CLOCK_SLACK_MS + 1), agent(1, "now")]).found).toBe(true);
  });

  it("a notice without words of the operator does not end the answer", () => {
    const notice = mkTurn(2, { items: [{ item: "SystemReminder", preview: "x" }] });
    expect(read([ask(0, "which one?"), agent(1, "wait"), notice, agent(3, "done")])).toEqual({ found: true, later: false, text: "done" });
  });

  it("without the question, or when it is not there, it is the last answer", () => {
    const turns = [ask(0, "a"), agent(1, "one"), ask(2, "b"), agent(3, "two")];
    expect(read(turns)).toEqual({ found: false, later: false, text: "two" });
    expect(lastText(answerTo(turns, null).turns)?.text).toBe("two");
  });
});

describe("the text", () => {
  it("is the last one with words, with its turn", () => {
    const turns = [agent(1, "one", "two"), agent(2, " ")];
    expect(lastText(turns)).toEqual({ text: "two", turn: turns[0] });
    expect(lastText([])).toBeNull();
  });

  it("of a message that is being written leaves the thinking out", () => {
    const blocks = [{ kind: "thinking" as const, text: "hm" }, { kind: "text" as const, text: "It is" }];
    expect(writtenText({ secs: 1, cut: false, blocks })).toBe("It is");
    expect(writtenText({ secs: 1, cut: false, blocks: blocks.slice(0, 1) })).toBeNull();
    expect(writtenText(undefined)).toBeNull();
  });
});

describe("how a column stands", () => {
  const asked = { text: "x", at: AT };
  const idle = (since: number): HubRow => rowOf({}, { state: "waiting", since_unix: since });

  it("a question sent a moment ago is on its way until the agent ends a turn, or for a minute", () => {
    expect(onItsWay(idle(AT / 1000 - 30), asked, AT + 1_000)).toBe(true);
    expect(onItsWay(idle(AT / 1000 - 30), asked, AT + START_MS)).toBe(false);
    expect(onItsWay(idle(AT / 1000 + 5), asked, AT + 6_000)).toBe(false);
    expect(onItsWay(rowOf({}, { state: "working", since_unix: AT / 1000 }), asked, AT + 1_000)).toBe(true);
    expect(onItsWay(rowOf({ blocked: true }), asked, AT + 1_000)).toBe(false);
    expect(onItsWay(rowOf({ pane_dead: true }), asked, AT + 1_000)).toBe(false);
  });

  it("is finished when nothing more comes by itself", () => {
    expect(isFinished(idle(AT / 1000 - 30), asked, AT + 1_000)).toBe(false);
    expect(isFinished(idle(AT / 1000 + 5), asked, AT + 6_000)).toBe(true);
    expect(isFinished(rowOf({}, { state: "working" }), null, AT)).toBe(false);
    expect(isFinished(rowOf({ blocked: true }), null, AT)).toBe(false);
    expect(isFinished(rowOf({ pane_dead: true }), asked, AT)).toBe(true);
    expect(isFinished(null, asked, AT)).toBe(true);
    expect(progressText(3, 0, 3)).toBe("All 3 finished");
    expect(progressText(1, 1, 3)).toBe("1 of 3 finished, 1 asks you something");
  });

  it("names that are alike are told apart, others are left alone", () => {
    const rows = joinHub(
      [mkTerm("a", { label: "Fix the cache", harness: "claude" }), mkTerm("b", { label: "Fix the cache", harness: "omp" }), mkTerm("c", { label: "Docs" })],
      [],
      { labels: {}, pins: new Set() },
    );
    expect(columnNames(["a", "b", "c", "gone"], [...rows, null])).toEqual([
      { name: "Fix the cache", hint: "claude" },
      { name: "Fix the cache", hint: "omp" },
      { name: "Docs", hint: null },
      { name: "gone", hint: null },
    ]);
  });
});
