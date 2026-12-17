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
  isOpen,
  isVisible,
  kindOf,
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
};

describe("kindOf", () => {
  it("covers all 14 Item variants", () => {
    expect(Object.keys(FIXTURES)).toHaveLength(14);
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

  it("the six system variants and Thinking are system, whoever the role", () => {
    for (const v of ["SystemReminder", "MemoryInjection", "ModeChange", "TimeGap", "Raw", "Image", "Thinking"] as const) {
      expect(kindOf(human, FIXTURES[v])).toBe("system");
      expect(kindOf(asst, FIXTURES[v])).toBe("system");
    }
  });
});

describe("preset and visibility", () => {
  it("mine and claude open, shell and tools folded", () => {
    expect(DEFAULT_KIND_STATES).toEqual({ mine: "open", claude: "open", shell: "folded", tools: "folded" });
    expect(KIND_CHIPS).toEqual(["mine", "claude", "shell", "tools"]);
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
    expect(countByKind(groupTurns([h, a]).blocks)).toEqual({ mine: 3, claude: 2, shell: 2, tools: 1 });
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
    expect(KIND_CHIPS.map((k) => kindLabel(k, "claude"))).toEqual(["Mine", "Claude", "Shell", "Tools"]);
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
});
