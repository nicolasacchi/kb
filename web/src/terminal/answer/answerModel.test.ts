// Answer from the list: which rows ask something that can be answered, what an answer names, and which lines
// of the screen a row shows.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub } from "../hub/termHub";
import { choiceKeysFor } from "../phone/choiceKeys";
import { SCREEN_LINES, answerKeys, askingOf, markedOption, movesOnly, promptLines } from "./answerModel";

const REQUEST = { kind: "permission", tool: "Bash", summary: "cargo test" } as const;

const rowOf = (live: Partial<LiveStatusRow> = {}, term: Partial<TermRow> = {}) =>
  joinHub(
    [mkTerm("a", term)],
    [mkLive("s-a", { term: "a", blocked: true, blocked_since_unix: 100, request: { ...REQUEST }, ...live })],
    { labels: {}, pins: new Set() },
  )[0];

describe("askingOf", () => {
  it("names the question: the session, the second it was raised, the request as the daemon sent it", () => {
    expect(askingOf(rowOf())?.expect).toEqual({ session_id: "s-a", blocked_since_unix: 100, request: REQUEST });
    expect(askingOf(rowOf({ request: undefined }))?.expect.request).toBeNull();
  });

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
    ["a block whose start is not known", rowOf({ blocked_since_unix: undefined })],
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

describe("promptLines", () => {
  it("drops blank lines and box rules, keeps the text and its indent", () => {
    expect(promptLines(["done", "", "\u2500\u2500\u2500\u2500", " Do you want to proceed?", " \u276f 1. Yes", "\u256d\u2500\u2500\u256e", "   2. No"])).toEqual([
      "done",
      " Do you want to proceed?",
      " \u276f 1. Yes",
      "   2. No",
    ]);
  });

  it("keeps the end, where the prompt is", () => {
    const all = Array.from({ length: SCREEN_LINES + 5 }, (_, i) => `line ${i}`);
    const kept = promptLines(all);
    expect(kept).toHaveLength(SCREEN_LINES);
    expect(kept.at(-1)).toBe(all.at(-1));
  });
});

describe("markedOption", () => {
  it("is the label of the one marked line, inside a box or not, for each of the marks", () => {
    expect(markedOption([" Bash: ls", " \u276f Approve", "   Deny"])).toBe("Approve");
    expect(markedOption(["\u2502 Bash: ls        \u2502", "\u2502   Approve       \u2502", "\u2502 \uf054 Deny          \u2502"])).toBe("Deny");
    expect(markedOption(["> Approve Once"])).toBe("Approve Once");
  });

  it("null when no line is marked, or more than one", () => {
    expect(markedOption(["  Approve", "  Deny", " \u276f"])).toBeNull();
    expect(markedOption([" \u276f Approve", "   Deny", "> a draft in the composer"])).toBeNull();
    expect(markedOption([])).toBeNull();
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
