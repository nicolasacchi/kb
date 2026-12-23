// Answer from the list: which rows ask something that can be answered, which keys are offered and how they are
// named, and how much of a prompt is shown.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub } from "../hub/termHub";
import { choiceKeysFor } from "../phone/choiceKeys";
import { SHOWN_COLS, SHOWN_LINES, answerKeys, askingOf, markedOption, movesOnly, shownLines, withOption } from "./answerModel";

const REQUEST = { kind: "permission", tool: "Bash", summary: "cargo test" } as const;

const rowOf = (live: Partial<LiveStatusRow> = {}, term: Partial<TermRow> = {}) =>
  joinHub(
    [mkTerm("a", term)],
    [mkLive("s-a", { term: "a", blocked: true, blocked_since_unix: 100, request: { ...REQUEST }, ...live })],
    { labels: {}, pins: new Set() },
  )[0];

describe("askingOf", () => {
  it("another question has another key", () => {
    const keys = [
      rowOf(),
      rowOf({ blocked_since_unix: 101 }),
      rowOf({ request: { ...REQUEST, summary: "rm -rf build" } }),
      rowOf({ request: undefined }),
    ].map((r) => askingOf(r)?.key);
    expect(new Set(keys).size).toBe(4);
    expect(askingOf(rowOf())?.key).toBe(keys[0]);
  });

  it.each([
    ["a session that asks nothing", rowOf({ blocked: false })],
    ["a session that is not known to be in this terminal", rowOf({ term: undefined })],
    ["a session that is in another terminal", rowOf({ term: "b" })],
    ["an ended terminal", rowOf({}, { pane_dead: true })],
    ["only the list's own flag, with no live row", joinHub([mkTerm("a", { blocked: true })], [], { labels: {}, pins: new Set() })[0]],
  ])("null for %s", (_name, row) => {
    expect(askingOf(row)).toBeNull();
  });
});

describe("movesOnly", () => {
  it("is true for Up and Down alone, in every plan with keys", () => {
    const plans: Array<[string, BlockedRequest | undefined]> = [
      ["claude", undefined],
      ["omp", { ...REQUEST }],
      ["omp", { kind: "question", options: ["Alpha", "Beta"] }],
    ];
    for (const [harness, request] of plans) {
      const plan = choiceKeysFor(harness, request);
      if (plan.mode !== "keys") throw new Error("a plan with keys");
      expect([...plan.buttons, ...plan.more].filter(movesOnly).map((b) => b.id).sort()).toEqual(["Down", "Up"]);
    }
  });
});

describe("shownLines", () => {
  it("is the prompt as it is, up to a limit; what is left out leaves a mark", () => {
    const whole = [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"];
    expect(shownLines(whole)).toEqual(whole);
    const long = Array.from({ length: SHOWN_LINES + 1 }, (_, i) => `line ${i}`);
    expect(shownLines(long)).toEqual(["\u2026", ...long.slice(1)]);
    expect(shownLines(["x".repeat(SHOWN_COLS)])).toEqual(["x".repeat(SHOWN_COLS)]);
    expect(shownLines(["x".repeat(SHOWN_COLS + 1)])).toEqual([`${"x".repeat(SHOWN_COLS)}\u2026`]);
  });
});

describe("markedOption", () => {
  it("is the label of the one marked line, for each of the marks", () => {
    expect(markedOption([" Bash: ls", " \u276f Approve", "   Deny"])).toBe("Approve");
    expect(markedOption(["   Approve", " \uf054 Deny"])).toBe("Deny");
  });

  it("null when no line is marked, or more than one", () => {
    expect(markedOption(["  Approve", "  Deny", " \u276f"])).toBeNull();
    expect(markedOption([" \u276f Approve", " \u276f Deny"])).toBeNull();
    expect(markedOption([])).toBeNull();
  });
});

describe("withOption", () => {
  it("names a digit with the words of its option, the lowest line that has it; any other key keeps its name", () => {
    const plan = choiceKeysFor("claude", undefined);
    if (plan.mode !== "keys") throw new Error("a plan with keys");
    const prompt = [" 1. a line of the plan", " Proceed?", " \u276f 1. Yes", "   2) No"];
    const names = plan.buttons.map((b) => [b.id, withOption(b, prompt).aria]);
    expect(names.slice(0, 3)).toEqual([["1", "1. Yes"], ["2", "2. No"], ["3", "Choose 3"]]);
    expect(names.slice(4)).toEqual(plan.buttons.slice(4).map((b) => [b.id, b.aria]));
  });
});

describe("answerKeys", () => {
  const ids = (harness: string, request: BlockedRequest | undefined, marked: string | null) =>
    answerKeys(choiceKeysFor(harness, request), marked).map((b) => `${b.label}:${b.seq.join("+")}`);

  it("where every option has its digit there is no Enter, Up or Down, marked or not", () => {
    const claude = ["1:1", "2:2", "3:3", "4:4", "y:y", "n:n", "Esc:Esc"];
    expect(ids("claude", { ...REQUEST }, null)).toEqual(claude);
    expect(ids("claude", { ...REQUEST }, "1. Yes")).toEqual(claude);
  });

  it("else Enter carries the option it takes; no key trusts the selection to be where it was", () => {
    expect(ids("omp", { ...REQUEST }, "Approve")).toEqual(["Deny:Esc", ":Up", ":Down", "Approve:Enter"]);
    expect(ids("omp", { kind: "question", options: ["Alpha", "Beta"] }, "Beta")).toEqual([":Up", ":Down", "Beta:Enter"]);
  });

  it("with no marked option only what names its own answer is left", () => {
    expect(ids("omp", { ...REQUEST }, null)).toEqual(["Deny:Esc"]);
    expect(ids("omp", { kind: "question", options: ["Alpha", "Beta"] }, null)).toEqual([]);
  });

  it("none for a harness whose prompts were never observed", () => {
    expect(ids("codex", { ...REQUEST }, "Approve")).toEqual([]);
  });
});
