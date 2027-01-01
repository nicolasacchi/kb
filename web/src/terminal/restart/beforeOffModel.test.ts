import { describe, expect, it } from "vitest";
import { groupHub } from "../hub/hubGroups";
import { mkLive, mkTerm, ordered } from "../hub/switchTestKit";
import { chipsOf, consequences, headOf, holdOrder, lineOf, mayRun, memoryLine, NO_ORDER, offRow, standOf, stoodOf, type KbText, type OffRow } from "./beforeOffModel";

const NOW = 2_000_000;
const rows = ordered(
  [mkTerm("ask", { blocked: true }), mkTerm("work"), mkTerm("cmd"), mkTerm("done"), mkTerm("new", { session_id: null })],
  [
    mkLive("s-ask", { blocked: true, request: { kind: "question", question: "Which one?" } }),
    mkLive("s-work", { state: "working", last_tool: "Bash", last_tool_at: 500 }),
    mkLive("s-cmd", { background: { agent: 2, shell: 1, other: 0 } }),
    mkLive("s-done", { last_line: "All tests pass. Nothing else to do." }),
  ],
);
const row = (id: string) => rows.find((r) => r.term.id === id)!;
const NOTHING: KbText = { panel: null, message: false };
const off = (id: string, typed: boolean | null | undefined, done = true, kb: KbText = NOTHING): OffRow =>
  offRow(row(id), { done, of: new Map(typed === undefined ? [] : [[id, typed]]) }, kb, NOW);
const said = (r: OffRow): string => `${standOf(r, NOW).word} | ${lineOf(r)}`;
const costs = (rs: OffRow[]): string[] => headOf(rs).costs.map((c) => c.text);

describe("how a terminal stands", () => {
  it("is the first of asking, at work, a command beside it, finished, and no word", () => {
    expect(["ask", "work", "cmd", "done", "new"].map((id) => stoodOf(row(id)))).toEqual(["asks", "work", "command", "finished", null]);
  });

  it("says how it stands and one thing more, and the time apart from both", () => {
    expect(said(off("ask", false))).toBe("Is asking you | Which one?");
    expect(said(off("work", false))).toBe("At work | Last tool: Bash");
    expect(said(off("cmd", false))).toBe("Has a command running | 1 command, 2 helpers");
    expect(said(off("done", false))).toBe("Has finished | All tests pass.");
    expect(standOf(off("done", false), NOW).more).toContain("since ");
  });

  it("does not call helpers a command", () => {
    const [helpers] = ordered([mkTerm("h")], [mkLive("s-h", { background: { agent: 1, shell: 0, other: 0 } })]);
    const r = offRow(helpers, { done: true, of: new Map([["h", false]]) }, NOTHING, NOW);
    expect(said(r)).toBe("Has helpers at work | 1 helper");
    expect(consequences(r)).toEqual(["Its helpers stop."]);
  });

  it("says on the closed row that text waits, or that the session is not saved", () => {
    expect(said(off("done", true))).toBe("Typed, not sent | All tests pass.");
    expect(said({ ...off("work", false), unsaved: "x" })).toBe("At work | Not saved: look here before you switch off");
  });
});

describe("a terminal that does not answer", () => {
  const silent = mkTerm("mute", { stale: true });

  it("is listed as not known, never as finished or over", () => {
    const [r] = ordered([silent], [mkLive("s-mute")]);
    expect(mayRun(r)).toBe(true);
    expect(stoodOf(r)).toBeNull();
    expect(costs([offRow(r, { done: true, of: new Map() }, NOTHING, NOW)])[0]).toBe("1 is not known to kb: look there before you switch off.");
  });

  it("is still at work when its agent says so", () => {
    expect(stoodOf(ordered([silent], [mkLive("s-mute", { state: "working" })])[0])).toBe("work");
  });

  it("has its place among the others", () => {
    const { groups } = holdOrder(NO_ORDER, groupHub(ordered([silent, mkTerm("b", { cwd: "/work/mute" })])));
    expect(groups.flatMap((g) => g.live.map((r) => r.term.id)).sort()).toEqual(["b", "mute"]);
  });

  it("a program that ended is over", () => {
    expect(mayRun(ordered([mkTerm("dead", { pane_dead: true, stale: true })])[0])).toBe(false);
  });
});

describe("what switching off costs", () => {
  it("has the same number of lines whatever the rows do", () => {
    const all = headOf([off("ask", false), off("work", true), off("cmd", null), off("done", false)]);
    const quiet = headOf([off("done", false)]);
    expect(all.costs).toHaveLength(quiet.costs.length);
    expect(all.count).toBe("4 terminals are open.");
    expect(all.first).toBe("You can switch off.");
    expect(all.costs[0].text).toContain("1 stops in the middle.");
    expect(all.costs[3].text).toBe("1 has text that was not sent: it is lost. 1 cannot be read: look there before you switch off.");
    expect(quiet.costs[3]).toEqual({ text: "No text waits in an input box.", isNone: true });
  });

  it("never says that nothing stops while one is not known", () => {
    expect(costs([off("done", false), off("new", false)])[0]).toBe("1 is not known to kb: look there before you switch off.");
  });

  it("does not say yes on rows that are old", () => {
    expect(headOf([off("done", false)], true).first).toBe("kb cannot look now. What stands here may be old.");
  });

  it("counts a box that cannot be read apart, and not as quiet", () => {
    expect(chipsOf([off("done", null)], "all").map((c) => c.id)).toEqual(["all", "unreadable"]);
  });

  it("never says nothing is lost before the box was read, or when it cannot be", () => {
    expect(consequences(off("done", false))).toEqual(["Nothing is lost."]);
    expect(consequences(off("done", null))).toEqual(["kb cannot read its input box: look there for text you did not send."]);
    expect(consequences(off("done", undefined, false))).toEqual(["Looking at its input box."]);
    expect(consequences(off("done", true))).toEqual(["The text in its input box is lost."]);
  });

  it("says what becomes of words typed in kb", () => {
    const kb = (k: KbText): string[] => consequences(off("done", false, true, k));
    expect(kb({ panel: true, message: false })).toEqual(["The text you typed in the side panel stays in this browser for 14 days."]);
    expect(kb({ panel: false, message: false })).toEqual(["The text you typed in the side panel is lost: this browser does not store it."]);
    expect(kb({ panel: null, message: true })).toEqual(["The message you typed in kb stays in this browser for one day."]);
    expect(chipsOf([off("done", false, true, { panel: null, message: true })], "all").map((c) => c.id)).toEqual(["all", "typed"]);
  });

  it("puts a session that is not saved before everything", () => {
    const bad = { ...off("done", false), unsaved: "Not saved since 14:05." };
    expect(headOf([bad]).first).toBe("Wait: 1 is not saved.");
    expect(headOf([bad, bad]).first).toBe("Wait: 2 are not saved.");
    expect(consequences(bad)[0]).toBe("Not saved since 14:05.");
  });
});

describe("memory", () => {
  const held = (id: string, anon: number | null): OffRow => {
    const o = off(id, false);
    const memory = { current_bytes: 1, anon_bytes: anon, swap_bytes: 0, peak_bytes: null, shmem_bytes: null };
    return { ...o, row: { ...o.row, term: { ...o.row.term, memory } } };
  };

  it("says what these use only when every one of them says it", () => {
    expect(memoryLine(null, [held("done", 1)])).toBeNull();
    expect(memoryLine(1, [held("done", 1), held("work", null)])).not.toContain("about");
    expect(memoryLine(1, [held("done", 1), held("work", 1)])).toContain("These 2 use about");
  });
});

describe("holdOrder", () => {
  it("keeps the first order when states change, and puts a new terminal at the end", () => {
    const at = (working: string) =>
      groupHub(
        ordered(
          [mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p2" })],
          [mkLive(`s-${working}`, { state: "working" })],
        ),
      );
    const first = holdOrder(NO_ORDER, at("b"));
    const then = holdOrder(first.held, at("a"));
    expect(then.groups.map((g) => g.key)).toEqual(first.groups.map((g) => g.key));
    const more = holdOrder(then.held, groupHub(ordered([mkTerm("z", { cwd: "/w/p0", blocked: true }), mkTerm("a", { cwd: "/w/p1" }), mkTerm("b", { cwd: "/w/p2" })])));
    expect(more.groups.map((g) => g.project)).toEqual(["p2", "p1", "p0"]);
  });
});
