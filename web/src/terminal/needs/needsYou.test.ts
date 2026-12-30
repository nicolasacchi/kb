import { describe, expect, it } from "vitest";
import type { ConversationResult, LiveStatusRow } from "../../api/sessions";
import { describeActivity } from "../hub/activity";
import { mkTerm } from "../hub/switchTestKit";
import { captureMtime, deriveNeeds, firstLine, GENERIC_NEEDS_TEXT, needsKey, needWord, type NeedsYou } from "./needsYou";

const SINCE = 1_700_000_000;

function live(over: Partial<LiveStatusRow> = {}): LiveStatusRow {
  return { session_id: "sid-1", blocked: true, blocked_since_unix: SINCE, ...over } as LiveStatusRow;
}

function conv(
  gen: string,
  ask: { kind?: string; q: string; options?: string[]; pending?: boolean } | null,
  earlier: { q: string } | null = null,
): ConversationResult {
  const mk = (n: number, a: { kind?: string; q: string; options?: string[]; pending?: boolean } | null) => ({
    n,
    id: `t-${n}`,
    ts: null,
    prompt: "p",
    answer: null,
    asks: a ? [{ kind: a.kind ?? "ask", q: a.q, options: a.options ?? [], answer: null, pending: a.pending ?? true }] : [],
    commits: [],
    files_touched: 0,
    errors: 0,
    subagents: { n: 0, errors: 0 },
  });
  const rows = [...(earlier ? [mk(1, { q: earlier.q })] : []), mk(2, ask)];
  return {
    kind: "ok",
    kb: "demo",
    conversation: { schema: "conversation/1", total: rows.length, from: 1, next_cursor: null, capture_gen: gen, unchanged: false, rows },
  };
}

describe("deriveNeeds", () => {
  it("is null unless the row is blocked", () => {
    expect(deriveNeeds(undefined, undefined)).toBeNull();
    expect(deriveNeeds(live({ blocked: false }), conv(`${SINCE + 5}-2`, { q: "Q?" }))).toBeNull();
  });

  it("takes the pending ask of a capture at least as new as the block", () => {
    const n = deriveNeeds(live(), conv(`${SINCE}-2`, { q: "Which db?", options: ["pg", "sqlite"] }));
    expect(n).toMatchObject({ kind: "question", text: "Which db?", options: ["pg", "sqlite"], source: "capture", sinceUnix: SINCE });
  });

  it("a plan ask is kind plan", () => {
    expect(deriveNeeds(live(), conv(`${SINCE + 1}-2`, { kind: "plan", q: "Approve plan?" }))?.kind).toBe("plan");
  });

  it("only the last row's pending ask counts", () => {
    const c = conv(`${SINCE + 1}-2`, null, { q: "old question" });
    const n = deriveNeeds(live({ detail_reason: "Claude needs permission" }), c);
    expect(n?.source).toBe("beat");
    expect(n?.text).toBe("Claude needs permission");
  });

  it("a capture OLDER than the block never supplies the question", () => {
    const n = deriveNeeds(live({ detail_reason: "beat text" }), conv(`${SINCE - 1}-2`, { q: "stale question" }));
    expect(n).toMatchObject({ source: "beat", text: "beat text", kind: "permission" });
  });

  it("missing blocked_since_unix or a bad capture_gen is never trusted", () => {
    const noSince = live({ detail_reason: "r" });
    delete (noSince as { blocked_since_unix?: number }).blocked_since_unix;
    expect(deriveNeeds(noSince, conv(`${SINCE + 9}-2`, { q: "Q" }))?.source).toBe("beat");
    expect(deriveNeeds(live({ detail_reason: "r" }), conv("garbage", { q: "Q" }))?.source).toBe("beat");
    expect(captureMtime("12-3")).toBe(12);
    expect(captureMtime("12")).toBeNull();
    expect(captureMtime("-3")).toBeNull();
  });

  it("a blocked tool alone is a permission with the generic text", () => {
    const n = deriveNeeds(live({ blocked_tool: "Bash" }), undefined);
    expect(n).toMatchObject({ kind: "permission", tool: "Bash", text: GENERIC_NEEDS_TEXT, source: "none" });
  });

  it("nothing known falls to the generic attention text", () => {
    expect(deriveNeeds(live(), { kind: "none" })).toMatchObject({ kind: "attention", text: "Waiting for you", source: "none" });
  });

  describe("the request the live row carries", () => {
    const bash = { kind: "permission" as const, tool: "Bash", summary: "Run cargo test -p kb-server" };

    it("is the text while no capture knows the question, ahead of the bare reason", () => {
      const n = deriveNeeds(live({ request: bash, detail_reason: "Claude needs your permission to use Bash" }), undefined);
      expect(n).toMatchObject({
        kind: "permission",
        text: "Run cargo test -p kb-server",
        tool: "Bash",
        source: "request",
        sinceUnix: SINCE,
      });
      const stale = conv(`${SINCE - 1}-2`, { q: "stale question" });
      expect(deriveNeeds(live({ request: bash }), stale)?.text).toBe("Run cargo test -p kb-server");
    });

    it("gives way to the question of a capture at least as new as the block", () => {
      const row = live({ request: { kind: "question", question: "Which db?" } });
      expect(deriveNeeds(row, undefined)?.source).toBe("request");
      const n = deriveNeeds(row, conv(`${SINCE}-2`, { q: "Which db?\nIt decides the schema.", options: ["pg"] }));
      expect(n).toMatchObject({ source: "capture", text: "Which db?\nIt decides the schema.", options: ["pg"] });
    });

    it("keeps its own kind and options, and is one line whatever the harness sent", () => {
      const q = live({ request: { kind: "question", question: " Which\n\tdb?\u0007 ", options: ["pg", "sqlite"] } });
      expect(deriveNeeds(q, undefined)).toMatchObject({ kind: "question", text: "Which db?", options: ["pg", "sqlite"] });
      expect(deriveNeeds(live({ request: { kind: "plan", summary: "Ship it" } }), undefined)?.kind).toBe("plan");
    });

    it("without text it names the kind and leaves the text to the reason", () => {
      const r = { kind: "plan" as const, summary: " \n " };
      expect(deriveNeeds(live({ request: r, detail_reason: "why" }), undefined)).toMatchObject({
        kind: "plan",
        text: "why",
        source: "beat",
      });
      expect(deriveNeeds(live({ request: r }), undefined)).toMatchObject({ kind: "plan", text: GENERIC_NEEDS_TEXT, source: "none" });
    });

    it("says the same words as the terminal's row in the list", () => {
      const rows = [bash, { ...bash, question: "Allow it?" }, { kind: "question" as const, question: "Which\ndb?" }];
      for (const request of rows) {
        const row = live({ request });
        expect(deriveNeeds(row, undefined)?.text).toBe(describeActivity(mkTerm("t"), row, "needs", null).headline);
      }
    });
  });

  it("a permission is never replaced by the captured question, nor is a subagent's question", () => {
    const c = conv(`${SINCE + 5}-2`, { q: "Which db?" });
    const bash = { kind: "permission" as const, tool: "Bash", summary: "cargo test" };
    expect(deriveNeeds(live({ request: bash }), c)).toMatchObject({ kind: "permission", text: "cargo test", source: "request" });
    expect(deriveNeeds(live({ blocked_tool: "Bash", detail_reason: "why" }), c)).toMatchObject({ kind: "permission", text: "why" });
    const sub = { kind: "question" as const, question: "Which port?", asked_by: "helper" };
    expect(deriveNeeds(live({ request: sub }), c)).toMatchObject({ text: "Which port?", askedBy: "helper", source: "request" });
    // A question names its tool too, and is no permission for that.
    expect(deriveNeeds(live({ blocked_tool: "AskUserQuestion" }), c)).toMatchObject({ kind: "question", text: "Which db?", source: "capture" });
    expect(deriveNeeds(live({ blocked_tool: "AskUserQuestion" }), undefined)?.kind).toBe("question");
    expect(deriveNeeds(live({ blocked_tool: "ExitPlanMode" }), undefined)?.kind).toBe("plan");
  });

  it("a session that has ended asks nothing, whatever its last flag says", () => {
    for (const state of ["presumed_ended", "finished"] as const) expect(deriveNeeds(live({ state }), undefined)).toBeNull();
    expect(deriveNeeds(live({ state: "stalled" }), undefined)).not.toBeNull();
  });

  it("carries that kb is not sure and how many more wait, only when the row says so", () => {
    const row = (over: object): LiveStatusRow => live(over as Partial<LiveStatusRow>);
    expect(deriveNeeds(row({ asks_unsure: true, asks_more: 2 }), undefined)).toMatchObject({ unsure: true, more: 2 });
    for (const over of [{}, { asks_unsure: false, asks_more: 0 }, { asks_unsure: "yes", asks_more: -1 }]) {
      const n = deriveNeeds(row(over), undefined)!;
      expect("unsure" in n || "more" in n).toBe(false);
    }
  });

  it("last_line is secondary and never becomes the text", () => {
    const n = deriveNeeds(live({ last_line: "ran the tests" }), undefined);
    expect(n?.text).toBe(GENERIC_NEEDS_TEXT);
    expect(n?.lastLine).toBe("ran the tests");
    const c = deriveNeeds(live({ last_line: "ran the tests" }), conv(`${SINCE}-2`, { q: "Q?" }));
    expect(c?.lastLine).toBeUndefined();
  });

  it("markup in the source stays a plain string", () => {
    const evil = "<img src=x onerror=alert(1)>";
    const n = deriveNeeds(live(), conv(`${SINCE}-2`, { q: evil }));
    expect(n?.text).toBe(evil);
  });
});

it("needWord: one terminal needs you, any other count need you", () => {
  expect([0, 1, 2, 11].map((n) => `${n} ${needWord(n)}`)).toEqual(["0 need you", "1 needs you", "2 need you", "11 need you"]);
});

describe("PHONEMIN needsKey / firstLine", () => {
  const base: NeedsYou = { kind: "question", text: "Which one?", options: [], source: "capture", sinceUnix: 5 };

  it("is stable for the same ask and differs when the session, the block, the kind or the text differs", () => {
    expect(needsKey(base, "s1")).toBe(needsKey({ ...base, options: ["a"], source: "beat" }, "s1"));
    expect(needsKey(base, "s1")).not.toBe(needsKey(base, "s2"));
    expect(needsKey(base, "s1")).not.toBe(needsKey({ ...base, sinceUnix: 6 }, "s1"));
    expect(needsKey(base, "s1")).not.toBe(needsKey({ ...base, kind: "plan" }, "s1"));
    expect(needsKey(base, "s1")).not.toBe(needsKey({ ...base, text: "Another?" }, "s1"));
  });

  it("firstLine is the first non-empty trimmed line", () => {
    expect(firstLine("\n  \n  hello  \nworld")).toBe("hello");
    expect(firstLine("one line")).toBe("one line");
    expect(firstLine(" \n ")).toBe("");
  });
});

// ASKTODO: the subagent that asks is named in the needs-you block and leads the list row.
describe("asked by a subagent", () => {
  const request = { kind: "permission" as const, tool: "Bash", summary: "cargo test", asked_by: "judge-security" };

  it("carries the name, and nothing without one (an older hook or daemon)", () => {
    expect(deriveNeeds(live({ request }), undefined)).toMatchObject({ askedBy: "judge-security", tool: "Bash" });
    const plain = deriveNeeds(live({ request: { kind: "permission", tool: "Bash", summary: "cargo test" } }), undefined);
    expect(plain?.askedBy).toBeUndefined();
  });

  it("words the terminal's list row", () => {
    const act = describeActivity(mkTerm("t1"), live({ request }), "needs", SINCE);
    expect(act.headline).toBe("Asked by judge-security (Bash) · cargo test");
  });
});
