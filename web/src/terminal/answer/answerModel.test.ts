// Answer from the list: which rows ask something that can be answered, which keys are offered and how they are
// named, and how much of a prompt is shown.
import { describe, expect, it } from "vitest";
import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { mkLive, mkTerm } from "../hub/switchTestKit";
import { joinHub, type WholeTermRow } from "../hub/termHub";
import { choiceKeysFor } from "../phone/choiceKeys";
import { SHOWN_COLS, answerKeys, askingOf, markedOption, movesOnly, optionsOf, permissionKeys, refuses, shownLines, withOptions } from "./answerModel";

const REQUEST = { kind: "permission", tool: "Bash", summary: "cargo test" } as const;

const rowOf = (live: Partial<LiveStatusRow> = {}, term: Partial<WholeTermRow> = {}) =>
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
  it("is the text as it is; a line that is cut leaves a mark", () => {
    const whole = [" Do you want to proceed?", " \u276f 1. Yes", "   2. No"];
    expect(shownLines(whole)).toEqual(whole);
    expect(shownLines(["x".repeat(SHOWN_COLS)])).toEqual(["x".repeat(SHOWN_COLS)]);
    expect(shownLines(["x".repeat(SHOWN_COLS + 1)])).toEqual([`${"x".repeat(SHOWN_COLS)}\u2026`]);
  });
});

describe("text that hides or reorders itself", () => {
  it("shows as marks: the command reads here as it reads to the program", () => {
    expect(shownLines(["rm \u202e-rf\u202c \u2066a\u2069 b\u200bc\ufeff\u00ad"])).toEqual(["rm \ufffd-rf\ufffd \ufffda\ufffd b\ufffdc\ufffd\ufffd"]);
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

describe("withOptions", () => {
  it("names a digit with the words of its option, the lowest line that has it, and leaves out one without", () => {
    const plan = choiceKeysFor("claude", undefined);
    if (plan.mode !== "keys") throw new Error("a plan with keys");
    const prompt = [" 1. a line of the plan", " Proceed?", " \u276f 1. Yes", "   2) No"];
    const names = withOptions(plan.buttons, prompt).map((b) => [b.id, b.aria]);
    expect(names.slice(0, 2)).toEqual([["1", "1. Yes"], ["2", "2. No"]]);
    // Every other key keeps its name.
    expect(names.slice(2)).toEqual(plan.buttons.slice(4).map((b) => [b.id, b.aria]));
    expect(withOptions(plan.more, prompt)).toEqual([]);
  });
});

describe("refuses", () => {
  it("is true for Esc alone, in every plan with keys", () => {
    for (const harness of ["claude", "omp"]) {
      const plan = choiceKeysFor(harness, { ...REQUEST });
      if (plan.mode !== "keys") throw new Error("a plan with keys");
      expect([...plan.buttons, ...plan.more].filter(refuses).map((b) => b.seq)).toEqual([["Esc"]]);
    }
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

describe("optionsOf", () => {
  const options = ["Alpha", "Beta"];

  it("the reported options while the prompt has each on a row of its own, or was not read yet", () => {
    expect(optionsOf(options, [])).toEqual(options);
    expect(optionsOf(options, [" Which?", " \u276f \u25cb Alpha", "   [ ] Beta"])).toEqual(options);
    const long = "A long option that a narrow box wraps";
    expect(optionsOf([long], [" \u276f A long option that", "     a narrow box wraps"])).toEqual([long]);
    const code = ["`serde`", "**No** crate"];
    expect(optionsOf(code, [" \u276f \u25cb serde", "   \u25cb No crate"])).toEqual(code);
  });

  it("none once the form asks its next question", () => {
    expect(optionsOf(options, [" \u2713 Which?", "    \u2713 Alpha   Beta", " Which size?", " \u276f \u25cb Small"])).toEqual([]);
  });
});

describe("permissionKeys", () => {
  const of = (harness: string, prompt: string[]): string[] => {
    const plan = choiceKeysFor(harness, REQUEST);
    const keys = withOptions(answerKeys(plan, markedOption(prompt)), prompt);
    return permissionKeys(prompt.length > 0 ? keys : answerKeys(plan, null), prompt.length > 0).map((k) => `${k.place} ${k.key.id} ${k.label}`);
  };

  it("claude: Allow once is the plain Yes, Deny is Esc, what allows more keeps its own words, and a second No is not there", () => {
    expect(of("claude", ["Go?", " \u276f 1. Yes", "   2. Yes, and don't ask again for: cargo", "   3. No, and tell Claude what to do (esc)"])).toEqual([
      "allow 1 Allow once",
      "deny Esc Deny",
      "other 2 Yes, and don't ask again for: cargo",
    ]);
  });

  it("claude: with no plain Yes there is no Allow once", () => {
    expect(of("claude", ["Go?", " \u276f 1. Yes, for this session", "   2. No"])).toEqual(["deny Esc Deny", "other 1 Yes, for this session"]);
  });

  it("omp: the marked answer is Allow once only when it is the plain one", () => {
    const moves = ["move Up Up", "move Down Down"];
    expect(of("omp", [" \u276f Approve", "   Deny"])).toEqual(["allow Enter Allow once", "deny deny Deny", ...moves]);
    expect(of("omp", [" \u276f Approve Once", "   Deny"])[0]).toBe("allow Enter Allow once");
    expect(of("omp", ["   Approve", " \u276f Approve bash for this session"])).toEqual(["deny deny Deny", "other Enter Approve bash for this session", ...moves]);
    expect(of("omp", ["   Approve", " \u276f Deny"])).toEqual(["deny deny Deny", ...moves]);
    // It also sends the draft.
    expect(of("omp", ["   Approve", " \u276f Deny and send"])).toEqual(["deny deny Deny", "other Enter Deny and send", ...moves]);
  });

  it("before the screen was read the two answers hold their places", () => {
    expect(of("claude", [])).toEqual(["allow 1 Allow once", "deny Esc Deny"]);
  });
});
