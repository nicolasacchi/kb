// Conversation view: the closed kind table, turn grouping and fold lines.
// Pure: no React, no fetching, no terminal emulator. Every function is total
// over the generated wire types.
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { agentName } from "../harnessCaps";
import { resultSize } from "./leanTurn";

export type ItemKind = "mine" | "claude" | "shell" | "tools" | "system";
/** The kinds that own a chip. `system` is always hidden and has none. */
export type ChipKind = Exclude<ItemKind, "system">;
export type KindState = "open" | "folded";
export type KindStates = Record<ChipKind, KindState>;

export const KIND_CHIPS: readonly ChipKind[] = ["mine", "claude", "shell", "tools"];
export const KIND_LABELS: Record<ChipKind, string> = {
  mine: "Mine",
  claude: "Claude",
  shell: "Shell",
  tools: "Tools",
};

/** The chip label: the Claude chip names the running agent. */
export function kindLabel(kind: ChipKind, harness: string): string {
  return kind === "claude" ? agentName(harness) : KIND_LABELS[kind];
}

/** Mine and Claude open, Shell and Tools folded. */
export const DEFAULT_KIND_STATES: KindStates = {
  mine: "open",
  claude: "open",
  shell: "folded",
  tools: "folded",
};

function assertNever(x: never): never {
  throw new Error(`unclassified item variant: ${JSON.stringify(x)}`);
}

/**
 * The kind of one item. The `switch` is exhaustive over every `Item` variant:
 * a new variant fails typecheck at `assertNever`. Human versus assistant
 * `Prose` is decided by `turn.role`. A `Decision` is ONE item with two faces
 * (the prompt is Claude's, the answer is the operator's); `kindOf` answers
 * "claude" for the item as a whole and `decisionKinds` names both faces.
 */
export function kindOf(turn: Pick<Turn, "role">, item: Item): ItemKind {
  switch (item.item) {
    case "Prose":
      return turn.role === "human" ? "mine" : "claude";
    case "Command":
      return "mine";
    case "Decision":
      return "claude";
    case "ToolCall":
      // A shell call's result travels with the call.
      return item.kind === "shell" ? "shell" : "tools";
    case "KbCommand":
      return "shell";
    case "TaskEvent":
    case "WorkflowCard":
      return "tools";
    case "SystemReminder":
    case "MemoryInjection":
    case "ModeChange":
    case "TimeGap":
    case "Raw":
    case "Image":
    case "Thinking":
      return "system";
    default:
      return assertNever(item);
  }
}

/** The two faces of a `Decision`: the prompt is Claude's, the answer (when given) is mine. */
export function decisionKinds(item: Extract<Item, { item: "Decision" }>): {
  prompt: "claude";
  answer: "mine" | null;
} {
  return { prompt: "claude", answer: item.answer === null ? null : "mine" };
}

/** Is the item present as a row (expanded or as a fold line)? Never for `system`. */
export function isVisible(kind: ItemKind, _states: KindStates): boolean {
  return kind !== "system";
}

/** Is the item shown expanded under these states? Never for `system`. */
export function isOpen(kind: ItemKind, states: KindStates): boolean {
  return kind !== "system" && states[kind] === "open";
}

/** CONVFOLD: a per-block fold choice that beats the kind default until the kind chip flips. */
export type FoldOverride = "open" | "folded";

/**
 * Is the item shown expanded? A per-block override wins over the kind default; `system` is never
 * open (it is never rendered). The find's active hit is NOT part of this: the list ORs it in on top.
 */
export function effectiveOpen(kind: ItemKind, states: KindStates, override: FoldOverride | undefined): boolean {
  if (kind === "system") return false;
  return override === undefined ? isOpen(kind, states) : override === "open";
}

export interface TurnBlock {
  /** `null` for assistant turns that precede any human turn. */
  human: Turn | null;
  assistants: Turn[];
}

export interface GroupedTurns {
  blocks: TurnBlock[];
  hiddenSubagentTurns: number;
  visibleTurns: number;
}

/**
 * Human-turn blocks: one human turn plus the assistant turns that follow it
 * until the next human turn. Sidechain turns are dropped and counted. Order is
 * preserved, a turn whose items are all hidden still appears (header-only),
 * and the input is never mutated.
 */
export function groupTurns(turns: readonly Turn[]): GroupedTurns {
  const blocks: TurnBlock[] = [];
  let hiddenSubagentTurns = 0;
  let visibleTurns = 0;
  let cur: TurnBlock | null = null;
  for (const t of turns) {
    if (t.sidechain) {
      hiddenSubagentTurns += 1;
      continue;
    }
    visibleTurns += 1;
    if (t.role === "human") {
      cur = { human: t, assistants: [] };
      blocks.push(cur);
    } else {
      if (!cur) {
        cur = { human: null, assistants: [] };
        blocks.push(cur);
      }
      cur.assistants.push(t);
    }
  }
  return { blocks, hiddenSubagentTurns, visibleTurns };
}

/** Item counts per chip kind, for the chip badges. A `Decision` counts once per face. */
export function countByKind(blocks: readonly TurnBlock[]): Record<ChipKind, number> {
  const out: Record<ChipKind, number> = { mine: 0, claude: 0, shell: 0, tools: 0 };
  const visit = (t: Turn): void => {
    for (const it of t.items) {
      if (it.item === "Decision") {
        const f = decisionKinds(it);
        out[f.prompt] += 1;
        if (f.answer) out[f.answer] += 1;
        continue;
      }
      const k = kindOf(t, it);
      if (k !== "system") out[k] += 1;
    }
  };
  for (const b of blocks) {
    if (b.human) visit(b.human);
    for (const a of b.assistants) visit(a);
  }
  return out;
}

export const FOLD_LINE_MAX = 120;

function sourceText(kind: ItemKind, item: Item): { text: string; chars: number } {
  if (kind === "system") return { text: "", chars: 0 };
  let s = "";
  let extra = 0;
  switch (item.item) {
    case "ToolCall":
      s = item.headline;
      extra = item.result ? resultSize(item.result) : 0;
      break;
    case "KbCommand":
      s = `${item.verb} ${item.args}`;
      break;
    case "Prose":
      s = item.text;
      break;
    case "Decision":
      s = item.prompt;
      break;
    case "Command":
      s = item.args ? `${item.name} ${item.args}` : item.name;
      break;
    case "TaskEvent":
      s = item.subject;
      break;
    case "WorkflowCard":
      s = item.name ?? "";
      break;
    default:
      break;
  }
  return { text: s, chars: s.length + extra };
}

/**
 * The one-line stand-in for a folded item: the trimmed, whitespace-collapsed
 * source cut to 120 chars (an ellipsis only when cut), plus the character
 * count of the full source (for a tool call: headline plus the raw result).
 */
export function foldLine(kind: ItemKind, item: Item): { text: string; chars: number } {
  const { text, chars } = sourceText(kind, item);
  const flat = text.trim().replace(/\s+/g, " ");
  const cut = flat.length > FOLD_LINE_MAX ? `${flat.slice(0, FOLD_LINE_MAX)}…` : flat;
  return { text: cut, chars };
}
