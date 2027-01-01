import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { Role } from "../../api/generated/Role";
import type { ToolClass } from "../../api/generated/ToolClass";
import type { Turn } from "../../api/generated/Turn";
import {
  DEFAULT_KIND_STATES,
  FOLD_LINE_MAX,
  KIND_CHIPS,
  kindLabel,
  countByKind,
  decisionKinds,
  foldLine,
  groupTurns,
  effectiveOpen,
  foldKey,
  isOpen,
  isVisible,
  kindOf,
  NO_WORK,
  pictureCount,
  sameTurnWork,
  workLayout,
  type FoldOverride,
  type ItemKind,
} from "./convKinds";

const turn = (id: number, role: Role, items: Item[] = [], sidechain = false): Turn => ({
  id: `t-${id}`,
  ordinal: id,
  role,
  ts: null,
  sidechain,
  agent_id: null,
  items,
  raw_lines: [],
});

const prose = (text = "hello"): Item => ({ item: "Prose", text });
const tool = (kind: ToolClass, headline = "Read x", raw?: string): Item => ({
  item: "ToolCall",
  name: "T",
  kind,
  headline,
  input_view: {} as never,
  result: raw === undefined ? null : { preview: "p", is_error: false, raw },
  unpaired: false,
  path_for_link: null,
});

const thought = (text: string | null, len = text?.length ?? 0): Item => ({ item: "Thinking", empty: text === null, len, text });

const human = turn(0, "human");
const asst = turn(1, "assistant");

// One fixture per Item variant; the Record key type forces every variant to be
// listed, so a new variant fails typecheck here as well.
const FIXTURES: { [V in Item["item"]]: Extract<Item, { item: V }> } = {
  Prose: { item: "Prose", text: "x" },
  Thinking: { item: "Thinking", empty: true, len: 0, text: null },
  ToolCall: tool("file") as Extract<Item, { item: "ToolCall" }>,
  Command: { item: "Command", name: "/clear", args: null, stdout: null },
  TaskEvent: { item: "TaskEvent", id: "1", subject: "s", transition: "start" },
  WorkflowCard: { item: "WorkflowCard", name: "w", description: null, phases: [], task_id: null },
  KbCommand: { item: "KbCommand", verb: "recall", args: "q", result_view: null },
  MemoryInjection: { item: "MemoryInjection", items: [] },
  SystemReminder: { item: "SystemReminder", preview: "p" },
  Decision: { item: "Decision", prompt: "p", answer: "a" },
  ModeChange: { item: "ModeChange", mode: "plan" },
  TimeGap: { item: "TimeGap", secs: 1 },
  Raw: { item: "Raw", reason: "r" },
  Image: { item: "Image", mime: "image/png", sha256: null, inline_bytes: null, width: null, height: null },
  PeerMessage: { item: "PeerMessage", sent: false, name: "Garden path", text: "The path\nis open.", at: null, msg_id: null },
};

describe("a message between two sessions", () => {
  const got = FIXTURES.PeerMessage;

  it("is a kind of its own in either turn: not mine, not the agent's, and no filter counts or hides it", () => {
    expect(kindOf(human, got)).toBe("peer");
    expect(kindOf(asst, got)).toBe("peer");
    expect(KIND_CHIPS).not.toContain("peer");
    const n = countByKind(groupTurns([turn(0, "human", [prose()]), turn(1, "assistant", [got])]).blocks);
    expect(n).toEqual({ mine: 1, claude: 0, thinking: 0, shell: 0, tools: 0 });
    expect(isVisible("peer", DEFAULT_KIND_STATES)).toBe(true);
  });

  it("is one line that says who wrote it, until it is opened", () => {
    expect(isOpen("peer", DEFAULT_KIND_STATES)).toBe(false);
    expect(effectiveOpen("peer", DEFAULT_KIND_STATES, "open")).toBe(true);
    expect(foldLine("peer", got).text).toBe("Message from Garden path: The path is open.");
    expect(foldLine("peer", { ...got, sent: true, name: null }).text).toBe("Message to another session: The path is open.");
  });

  it("does not disappear in a run of work", () => {
    const t = turn(1, "assistant", [tool("file"), tool("file"), got, tool("file"), tool("file")]);
    const spans = workLayout([t], DEFAULT_KIND_STATES, new Map(), new Set(), null).get(t.id)?.spans ?? [];
    expect(spans.map((x) => [x.from, x.to])).toEqual([[0, 1], [3, 4]]);
  });
});

describe("kindOf", () => {
  it("covers all 15 Item variants", () => {
    expect(Object.keys(FIXTURES)).toHaveLength(15);
  });

  it("is exhaustive: an unknown variant is not assignable to Item", () => {
    // @ts-expect-error a variant the table does not know must fail typecheck
    const unknown: Item = { item: "Brand New", text: "x" };
    // At runtime the table refuses loudly rather than guessing.
    expect(() => kindOf(human, unknown)).toThrow(/unclassified/);
  });

  it("Prose follows the turn role", () => {
    expect(kindOf(human, prose())).toBe("mine");
    expect(kindOf(asst, prose())).toBe("claude");
  });

  it("human items: Command is mine", () => {
    expect(kindOf(human, FIXTURES.Command)).toBe("mine");
  });

  it("Decision is one item with two faces", () => {
    const d = FIXTURES.Decision;
    expect(kindOf(asst, d)).toBe("claude");
    expect(decisionKinds(d)).toEqual({ prompt: "claude", answer: "mine" });
    expect(decisionKinds({ ...d, answer: null })).toEqual({ prompt: "claude", answer: null });
  });

  it("a shell ToolCall is shell, every other class is tools", () => {
    expect(kindOf(asst, tool("shell"))).toBe("shell");
    for (const k of ["file", "delegate", "net", "plan", "mcp", "other"] as const) {
      expect(kindOf(asst, tool(k))).toBe("tools");
    }
  });

  it("KbCommand is shell; TaskEvent and WorkflowCard are tools", () => {
    expect(kindOf(asst, FIXTURES.KbCommand)).toBe("shell");
    expect(kindOf(asst, FIXTURES.TaskEvent)).toBe("tools");
    expect(kindOf(asst, FIXTURES.WorkflowCard)).toBe("tools");
  });

  it("the six system variants and an empty Thinking are system, whoever the role", () => {
    for (const v of ["SystemReminder", "MemoryInjection", "ModeChange", "TimeGap", "Raw", "Image", "Thinking"] as const) {
      expect(kindOf(human, FIXTURES[v])).toBe("system");
      expect(kindOf(asst, FIXTURES[v])).toBe("system");
    }
  });

  it("Thinking with text is its own kind; redacted, null or blank text stays hidden", () => {
    expect(kindOf(asst, thought("weigh the two plans"))).toBe("thinking");
    // A redacted block keeps its length but carries no text: nothing to open.
    expect(kindOf(asst, { item: "Thinking", empty: true, len: 812, text: null })).toBe("system");
    expect(kindOf(asst, { item: "Thinking", empty: false, len: 0, text: null })).toBe("system");
    expect(kindOf(asst, thought(""))).toBe("system");
    expect(kindOf(asst, thought(" \n\t "))).toBe("system");
  });
});

describe("pictureCount", () => {
  it("counts the pictures of a prompt, and none for an answer (a tool's pictures ride in it)", () => {
    expect(pictureCount(turn(0, "human", [prose()]))).toBe(0);
    expect(pictureCount(turn(0, "human", [prose(), FIXTURES.Image, FIXTURES.Image]))).toBe(2);
    expect(pictureCount(turn(1, "assistant", [prose(), FIXTURES.Image]))).toBe(0);
  });
});

describe("preset and visibility", () => {
  it("mine and claude open; thinking, shell and tools folded", () => {
    expect(DEFAULT_KIND_STATES).toEqual({ mine: "open", claude: "open", thinking: "folded", shell: "folded", tools: "folded" });
    expect(KIND_CHIPS).toEqual(["mine", "claude", "thinking", "shell", "tools"]);
  });
  it("system is never visible or open; chip kinds are rows", () => {
    for (const k of KIND_CHIPS) expect(isVisible(k, DEFAULT_KIND_STATES)).toBe(true);
    expect(isVisible("system", DEFAULT_KIND_STATES)).toBe(false);
    expect(isOpen("system", { ...DEFAULT_KIND_STATES })).toBe(false);
    expect(isOpen("mine", DEFAULT_KIND_STATES)).toBe(true);
    expect(isOpen("shell", DEFAULT_KIND_STATES)).toBe(false);
  });
});

describe("groupTurns", () => {
  it("groups assistants under the human turn that precedes them", () => {
    const ts = [turn(0, "human"), turn(1, "assistant"), turn(2, "assistant"), turn(3, "human"), turn(4, "assistant")];
    const g = groupTurns(ts);
    expect(g.blocks.map((b) => [b.human?.ordinal, b.assistants.map((a) => a.ordinal)])).toEqual([
      [0, [1, 2]],
      [3, [4]],
    ]);
    expect(g.visibleTurns).toBe(5);
    expect(g.hiddenSubagentTurns).toBe(0);
  });
  it("leading assistant turns form a block with no human", () => {
    const g = groupTurns([turn(0, "assistant"), turn(1, "human")]);
    expect(g.blocks[0]!.human).toBeNull();
    expect(g.blocks[0]!.assistants.map((a) => a.ordinal)).toEqual([0]);
    expect(g.blocks[1]!.human!.ordinal).toBe(1);
  });
  it("two humans in a row are two blocks", () => {
    expect(groupTurns([turn(0, "human"), turn(1, "human")]).blocks).toHaveLength(2);
  });
  it("drops sidechain turns and counts them", () => {
    const g = groupTurns([turn(0, "human"), turn(1, "assistant", [], true), turn(2, "assistant"), turn(3, "human", [], true)]);
    expect(g.hiddenSubagentTurns).toBe(2);
    expect(g.visibleTurns).toBe(2);
    expect(g.blocks).toHaveLength(1);
    expect(g.blocks[0]!.assistants.map((a) => a.ordinal)).toEqual([2]);
  });
  it("a 90% sidechain window reports the true visible count", () => {
    const ts: Turn[] = [];
    for (let i = 0; i < 40; i++) ts.push(turn(i, i % 10 === 0 ? "human" : "assistant", [], i % 10 !== 0));
    const g = groupTurns(ts);
    expect(g.visibleTurns).toBe(4);
    expect(g.hiddenSubagentTurns).toBe(36);
    expect(g.blocks).toHaveLength(4);
  });
  it("empty input", () => {
    expect(groupTurns([])).toEqual({ blocks: [], hiddenSubagentTurns: 0, visibleTurns: 0 });
  });
  it("a turn whose items are all hidden still appears (header-only)", () => {
    const g = groupTurns([turn(0, "human"), turn(1, "assistant", [FIXTURES.Raw, FIXTURES.Thinking])]);
    expect(g.blocks[0]!.assistants).toHaveLength(1);
  });
  it("does not mutate its input", () => {
    const ts = [turn(0, "human"), turn(1, "assistant", [], true)];
    const snap = JSON.stringify(ts);
    groupTurns(ts);
    expect(JSON.stringify(ts)).toBe(snap);
    expect(ts).toHaveLength(2);
  });
});

describe("countByKind", () => {
  it("counts items per chip kind, system excluded, Decision once per face", () => {
    const h = turn(0, "human", [prose("q"), FIXTURES.Command, FIXTURES.SystemReminder]);
    const a = turn(1, "assistant", [prose("a"), tool("shell"), tool("file"), FIXTURES.KbCommand, FIXTURES.Decision, FIXTURES.Thinking]);
    expect(countByKind(groupTurns([h, a]).blocks)).toEqual({ mine: 3, claude: 2, thinking: 0, shell: 2, tools: 1 });
  });
  it("counts thinking that has text and skips the empty ones", () => {
    const a = turn(1, "assistant", [thought("first"), FIXTURES.Thinking, tool("file"), thought("second"), thought(null)]);
    expect(countByKind(groupTurns([turn(0, "human", [prose("q")]), a]).blocks)).toEqual({ mine: 1, claude: 0, thinking: 2, shell: 0, tools: 1 });
  });
});

describe("foldLine", () => {
  const p = (text: string): Item => ({ item: "Prose", text });
  it("cuts at 120 with an ellipsis only when cut", () => {
    const long = "x".repeat(121);
    const f = foldLine("claude", p(long));
    expect(f.text).toBe(`${"x".repeat(FOLD_LINE_MAX)}…`);
    expect(f.chars).toBe(121);
  });
  it("exactly 120 is uncut", () => {
    const f = foldLine("claude", p("y".repeat(120)));
    expect(f.text).toBe("y".repeat(120));
    expect(f.chars).toBe(120);
  });
  it("trims and collapses whitespace runs", () => {
    expect(foldLine("mine", p("  a \n\n  b\t c  ")).text).toBe("a b c");
  });
  it("a tool call counts its result in chars and shows only the headline", () => {
    const f = foldLine("shell", tool("shell", "ls -la", "abcdef"));
    expect(f).toEqual({ text: "ls -la", chars: 6 + 6 });
  });
  it("KbCommand is verb plus args", () => {
    expect(foldLine("shell", FIXTURES.KbCommand)).toEqual({ text: "recall q", chars: 8 });
  });
  it("Command, TaskEvent, WorkflowCard and Decision have their own text", () => {
    expect(foldLine("mine", { item: "Command", name: "/x", args: "y", stdout: null }).text).toBe("/x y");
    expect(foldLine("mine", FIXTURES.Command).text).toBe("/clear");
    expect(foldLine("tools", FIXTURES.TaskEvent).text).toBe("s");
    expect(foldLine("tools", FIXTURES.WorkflowCard).text).toBe("w");
    expect(foldLine("claude", FIXTURES.Decision).text).toBe("p");
  });
  it("an empty source is empty with zero chars", () => {
    expect(foldLine("claude", p(""))).toEqual({ text: "", chars: 0 });
    expect(foldLine("tools", { ...FIXTURES.WorkflowCard, name: null })).toEqual({ text: "", chars: 0 });
  });
  it("system items have no fold line", () => {
    expect(foldLine("system" as ItemKind, FIXTURES.SystemReminder)).toEqual({ text: "", chars: 0 });
  });
  it("thinking shows its first non-empty line and the recorded length", () => {
    const t = thought("\n  \n  Weigh the two   plans first.\nThen pick one.", 4321);
    expect(foldLine("thinking", t)).toEqual({ text: "Weigh the two plans first.", chars: 4321 });
    const long = foldLine("thinking", thought(`${"z".repeat(200)}\nsecond line`));
    expect(long.text).toBe(`${"z".repeat(FOLD_LINE_MAX)}…`);
    expect(long.chars).toBe(212);
  });
});

describe("purity", () => {
  it("the three modules import neither react nor xterm and never fetch", () => {
    const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
      readFileSync(p: URL, enc: string): string;
    };
    for (const f of ["convKinds.ts", "convLinks.ts", "convCopy.ts"]) {
      const src = fs.readFileSync(new URL(f, import.meta.url), "utf8");
      expect(src, f).not.toMatch(/from\s+["'][^"']*(xterm|react)/);
      expect(src, f).not.toMatch(/\bfetch\(/);
    }
  });
});

describe("kindLabel", () => {
  it("claude keeps today's literals", () => {
    expect(KIND_CHIPS.map((k) => kindLabel(k, "claude"))).toEqual(["Mine", "Claude", "Thinking", "Shell", "Tools"]);
  });
  it("the Claude chip names the running agent; the others do not move", () => {
    expect(kindLabel("claude", "omp")).toBe("omp");
    expect(kindLabel("claude", "codex")).toBe("The agent");
    expect(kindLabel("mine", "omp")).toBe("Mine");
  });
});

describe("effectiveOpen (CONVFOLD)", () => {
  const folded = DEFAULT_KIND_STATES;
  const open = { ...DEFAULT_KIND_STATES, tools: "open", shell: "open" } as typeof DEFAULT_KIND_STATES;

  it("without an override it is the kind default", () => {
    expect(effectiveOpen("claude", folded, undefined)).toBe(true);
    expect(effectiveOpen("tools", folded, undefined)).toBe(false);
    expect(effectiveOpen("tools", open, undefined)).toBe(true);
  });

  it("an override beats the kind default in both directions", () => {
    expect(effectiveOpen("tools", folded, "open")).toBe(true);
    expect(effectiveOpen("tools", open, "folded")).toBe(false);
    expect(effectiveOpen("claude", folded, "folded")).toBe(false);
    expect(effectiveOpen("shell", folded, "folded")).toBe(false);
  });

  it("the system kind is never open, whatever the override", () => {
    expect(effectiveOpen("system", open, undefined)).toBe(false);
    expect(effectiveOpen("system", open, "open")).toBe(false);
    expect(effectiveOpen("system", folded, "folded")).toBe(false);
  });

  it("thinking is folded by default and opens by override or by its chip", () => {
    expect(effectiveOpen("thinking", folded, undefined)).toBe(false);
    expect(effectiveOpen("thinking", folded, "open")).toBe(true);
    expect(effectiveOpen("thinking", { ...folded, thinking: "open" }, undefined)).toBe(true);
  });
});

describe("workLayout (CVRICH1)", () => {
  const S = DEFAULT_KIND_STATES;
  const none: ReadonlyMap<string, FoldOverride> = new Map();
  const closed: ReadonlySet<string> = new Set();
  const failing: Item = { ...(tool("file", "Edit y") as Extract<Item, { item: "ToolCall" }>), result: { preview: "boom", is_error: true, raw: "" } };
  const gap: Item = { item: "TimeGap", secs: 600 };
  // Three assistant turns of work, then the answer.
  const t1 = turn(1, "assistant", [thought("plan"), tool("file", "Read a")]);
  const t2 = turn(2, "assistant", [FIXTURES.SystemReminder, tool("shell", "ls"), gap, failing]);
  const t3 = turn(3, "assistant", [tool("file", "Read b"), prose("done")]);
  const turns = [t1, t2, t3];
  const k = (t: Turn, i: number, kind: ItemKind): string => foldKey(t.id, i, kind);

  it("folds a run that crosses turns under its first member and covers the turns inside it", () => {
    const w = workLayout(turns, S, none, closed, null);
    const head = w.get(t1.id)!;
    expect(head.covered).toBe(false);
    expect(head.spans).toHaveLength(1);
    expect(head.spans[0]).toMatchObject({ from: 0, to: 1 });
    expect(head.spans[0]!.run).toEqual({
      key: k(t1, 0, "thinking"),
      open: false,
      members: [k(t1, 0, "thinking"), k(t1, 1, "tools"), k(t2, 1, "shell"), k(t2, 3, "tools"), k(t3, 0, "tools")],
      tools: 3,
      shell: 1,
      thinking: 1,
      failed: 1,
    });
    // The middle turn is all run (its reminder and its time gap fold away with it): nothing of it shows.
    expect(w.get(t2.id)).toEqual({ covered: true, spans: [] });
    // The last turn keeps its head and its prose; only the run's part is folded away.
    expect(w.get(t3.id)).toEqual({ covered: false, spans: [{ from: 0, to: 0, run: null }] });
  });

  it("a run of one is not grouped, and a block with no run is the shared empty layout", () => {
    const lone = turn(1, "assistant", [tool("file"), prose("ok"), thought("hmm")]);
    expect(workLayout([lone], S, none, closed, null)).toBe(NO_WORK);
    expect(workLayout([turn(1, "assistant", [prose("just words")])], S, none, closed, null)).toBe(NO_WORK);
  });

  it("prose, a decision and an open item each end a run", () => {
    const mid = turn(1, "assistant", [tool("file"), tool("file"), prose("so far"), tool("file"), tool("file"), FIXTURES.Decision, tool("file")]);
    const w = workLayout([mid], S, none, closed, null).get(mid.id)!;
    expect(w.spans.map((s) => [s.from, s.to, s.run?.tools])).toEqual([
      [0, 1, 2],
      [3, 4, 2],
    ]);
    // An item the operator opened is not a member: the run splits around it.
    const four = turn(1, "assistant", [tool("file"), tool("file"), tool("file"), tool("file"), tool("file")]);
    const opened = new Map<string, FoldOverride>([[k(four, 2, "tools"), "open"]]);
    expect(workLayout([four], S, opened, closed, null).get(four.id)!.spans.map((s) => [s.from, s.to])).toEqual([
      [0, 1],
      [3, 4],
    ]);
    // A kind that is open by its chip has no members at all.
    expect(workLayout([four], { ...S, tools: "open" }, none, closed, null)).toBe(NO_WORK);
  });

  it("the find's active hit stands alone and splits the folded run around itself", () => {
    const five = turn(1, "assistant", [tool("file"), tool("file"), tool("file"), tool("file"), tool("file")]);
    for (const active of [`${five.id}:2`, `${five.id}:2:raw`]) {
      expect(workLayout([five], S, none, closed, active).get(five.id)!.spans.map((s) => [s.from, s.to])).toEqual([
        [0, 1],
        [3, 4],
      ]);
    }
    // A hit elsewhere changes nothing.
    expect(workLayout([five], S, none, closed, "t-99:2").get(five.id)!.spans).toHaveLength(1);
  });

  it("an opened run hides nothing, covers no turn and keeps one row however its steps are toggled", () => {
    const open = new Set([k(t1, 0, "thinking")]);
    const w = workLayout(turns, S, none, open, null);
    expect([...w.keys()]).toEqual([t1.id]);
    const span = w.get(t1.id)!.spans[0]!;
    expect(span).toMatchObject({ from: 0, to: -1 });
    expect(span.run).toMatchObject({ open: true, members: [], tools: 3, shell: 1, thinking: 1, failed: 1 });
    // A step opened inside it, even the first one, does not split it or fold the steps after it.
    for (const i of [0, 1]) {
      const kind = i === 0 ? "thinking" : "tools";
      const stepOpen = new Map<string, FoldOverride>([[k(t1, i, kind), "open"]]);
      const again = workLayout(turns, S, stepOpen, open, null);
      expect([...again.keys()]).toEqual([t1.id]);
      expect(again.get(t1.id)!.spans).toHaveLength(1);
      expect(again.get(t1.id)!.spans[0]!.run?.key).toBe(k(t1, 0, "thinking"));
    }
  });

  it("a run that grows at its end keeps its key", () => {
    const more = turn(4, "assistant", [tool("shell", "make")]);
    const grown = [t1, t2, turn(3, "assistant", [tool("file", "Read b")]), more];
    const before = workLayout([t1, t2], S, none, closed, null).get(t1.id)!.spans[0]!.run!;
    const after = workLayout(grown, S, none, closed, null).get(t1.id)!.spans[0]!.run!;
    expect(after.key).toBe(before.key);
    expect(after.members).toHaveLength(before.members.length + 2);
  });

  it("sameTurnWork compares by value", () => {
    const a = workLayout(turns, S, none, closed, null);
    const b = workLayout(turns, S, new Map(), new Set(), null);
    for (const t of turns) expect(sameTurnWork(a.get(t.id), b.get(t.id))).toBe(true);
    expect(sameTurnWork(undefined, undefined)).toBe(true);
    expect(sameTurnWork(a.get(t1.id), undefined)).toBe(false);
    const open = workLayout(turns, S, none, new Set([k(t1, 0, "thinking")]), null);
    expect(sameTurnWork(a.get(t1.id), open.get(t1.id))).toBe(false);
    const grown = workLayout([...turns.slice(0, 2), turn(3, "assistant", [tool("file"), tool("file")])], S, none, closed, null);
    expect(sameTurnWork(a.get(t1.id), grown.get(t1.id))).toBe(false);
    expect(sameTurnWork(a.get(t2.id), grown.get(t2.id))).toBe(true);
  });
});
