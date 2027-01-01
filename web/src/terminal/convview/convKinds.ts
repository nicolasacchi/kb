// Conversation view: the closed kind table, turn grouping, fold lines and work runs.
// Pure: no React, no fetching, no terminal emulator. Every function is total
// over the generated wire types.
import type { Item } from "../../api/generated/Item";
import type { Turn } from "../../api/generated/Turn";
import { peerLabel } from "../../lib/peerMessage";
import { agentName } from "../harnessCaps";
import { resultSize } from "./leanTurn";

export type ItemKind = "mine" | "claude" | "thinking" | "shell" | "tools" | "peer" | "system";
/** The kinds that own a chip. `system` is always hidden and has none; `peer` is always one line that opens. */
export type ChipKind = Exclude<ItemKind, "system" | "peer">;
export type KindState = "open" | "folded";
export type KindStates = Record<ChipKind, KindState>;

export const KIND_CHIPS: readonly ChipKind[] = ["mine", "claude", "thinking", "shell", "tools"];
export const KIND_LABELS: Record<ChipKind, string> = {
  mine: "Mine",
  claude: "Claude",
  thinking: "Thinking",
  shell: "Shell",
  tools: "Tools",
};

/** The chip label: the Claude chip names the running agent. */
export function kindLabel(kind: ChipKind, harness: string): string {
  return kind === "claude" ? agentName(harness) : KIND_LABELS[kind];
}

/** Mine and Claude open; Thinking, Shell and Tools folded. */
export const DEFAULT_KIND_STATES: KindStates = {
  mine: "open",
  claude: "open",
  thinking: "folded",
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
 * CVRICH1: a `Thinking` item that carries text is a row of its own kind; an empty
 * (redacted) one stays hidden, since a row that cannot open is only noise.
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
    case "PeerMessage":
      // PEERMSG: another session's words. Not the person's and not the agent's answer.
      return "peer";
    case "SystemReminder":
    case "MemoryInjection":
    case "ModeChange":
    case "TimeGap":
    case "Raw":
    case "Image":
      return "system";
    case "Thinking":
      return item.text !== null && /\S/.test(item.text) ? "thinking" : "system";
    default:
      return assertNever(item);
  }
}

/**
 * How many pictures came with the operator's prompt; 0 for an assistant turn. A picture is a
 * `system` item, which no filter shows as a row, so the prompt itself says how many there are.
 */
export function pictureCount(turn: Pick<Turn, "role" | "items">): number {
  if (turn.role !== "human") return 0;
  let n = 0;
  for (const it of turn.items) if (it.item === "Image") n += 1;
  return n;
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

/** Is the item shown expanded under these states? Never for `system` and `peer`. */
export function isOpen(kind: ItemKind, states: KindStates): boolean {
  return kind !== "system" && kind !== "peer" && states[kind] === "open";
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
  const out: Record<ChipKind, number> = { mine: 0, claude: 0, thinking: 0, shell: 0, tools: 0 };
  const visit = (t: Turn): void => {
    for (const it of t.items) {
      if (it.item === "Decision") {
        const f = decisionKinds(it);
        out[f.prompt] += 1;
        if (f.answer) out[f.answer] += 1;
        continue;
      }
      const k = kindOf(t, it);
      if (k !== "system" && k !== "peer") out[k] += 1;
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
    case "PeerMessage":
      return { text: `${peerLabel(item.sent, item.name)}: ${item.text}`, chars: item.text.length };
    case "Thinking":
      // The first line that says something; the count is the transcript's own length.
      return { text: /^.*\S.*$/m.exec(item.text ?? "")?.[0] ?? "", chars: item.len };
    default:
      break;
  }
  return { text: s, chars: s.length + extra };
}

/**
 * The one-line stand-in for a folded item: the trimmed, whitespace-collapsed
 * source cut to 120 chars (an ellipsis only when cut), plus the character
 * count of the full source (for a tool call: headline plus the raw result;
 * for thinking: its first non-empty line and the recorded length).
 */
export function foldLine(kind: ItemKind, item: Item): { text: string; chars: number } {
  const { text, chars } = sourceText(kind, item);
  const flat = text.trim().replace(/\s+/g, " ");
  const cut = flat.length > FOLD_LINE_MAX ? `${flat.slice(0, FOLD_LINE_MAX)}…` : flat;
  return { text: cut, chars };
}

/** The fold key of one item face: what an override, a toggle and a work run are keyed by. */
export function foldKey(turnId: string, index: number, kind: ItemKind): string {
  return `${turnId}:${index}:${kind}`;
}

// CVRICH1 - work runs: the desktop folds a run of folded tool calls and thoughts under one row.
// Pure layout: which turn shows a run row, which items it folds away, which turns disappear.

/** The kinds a work run is made of. */
export type WorkKind = "tools" | "shell" | "thinking";

export function isWorkKind(kind: ItemKind): kind is WorkKind {
  return kind === "tools" || kind === "shell" || kind === "thinking";
}

/** One work run, as its row shows it. */
export interface WorkRun {
  /** The first member's fold key: the run's identity (its open state, the focus and scroll anchor). */
  key: string;
  open: boolean;
  /** Folded: every member's fold key, in order (a toggle folded into the run is found through it). Open: empty. */
  members: readonly string[];
  tools: number;
  shell: number;
  thinking: number;
  /** Member tool calls whose result is an error. */
  failed: number;
}

export interface WorkSpan {
  /** The first item index of the span. The run row stands here when `run` is set. */
  from: number;
  /** The last item index folded away; `from - 1` for an opened run (nothing is hidden). */
  to: number;
  /** Null when the run's row stands in an earlier turn. */
  run: WorkRun | null;
}

/** What one turn does about the runs that touch it. */
export interface TurnWork {
  /** Nothing of the turn shows, not even its head: all of it is inside a folded run that began earlier. */
  covered: boolean;
  /** In item order, never overlapping. */
  spans: readonly WorkSpan[];
}

/** By turn id; a turn no run touches has no entry. */
export type BlockWork = ReadonlyMap<string, TurnWork>;
export const NO_WORK: BlockWork = new Map();

const NO_MEMBERS: readonly string[] = [];

interface WorkFace {
  t: number;
  i: number;
  key: string;
  kind: WorkKind;
  failed: boolean;
  /** Effectively folded and not the find's active hit. */
  folded: boolean;
}

/**
 * The work runs of one block's assistant turns.
 *
 * A CHAIN is a maximal sequence of tools / shell / thinking faces; hidden (`system`) items and time
 * gaps do not end it, anything else does (prose, a decision, the block's end). Inside a chain:
 *   - a face whose key is in `openRuns` starts an OPENED run that reaches the chain's end: one row,
 *     nothing hidden. Steps opened or folded inside it do not split it, so it never re-folds by itself.
 *   - otherwise consecutive faces that are folded and not the find's active hit are a FOLDED run. It
 *     hides its members and every hidden item and time gap after them up to the face that ends it.
 *   - an open face, or the active hit, stands alone and splits the folded runs around it.
 * A run of one face is not grouped. No run crosses into the turn `breakAt` or one of `breaks`: a line stands before it,
 * or what was left behind begins or ends there.
 */
export function workLayout(
  turns: readonly Turn[],
  states: KindStates,
  overrides: ReadonlyMap<string, FoldOverride>,
  openRuns: ReadonlySet<string>,
  activeKey: string | null,
  breakAt: string | null = null,
  breaks?: ReadonlySet<string>,
): BlockWork {
  const out = new Map<string, { covered: boolean; spans: WorkSpan[] }>();
  const chain: WorkFace[] = [];
  const touch = (t: number): { covered: boolean; spans: WorkSpan[] } => {
    const id = turns[t].id;
    let w = out.get(id);
    if (!w) {
      w = { covered: false, spans: [] };
      out.set(id, w);
    }
    return w;
  };
  const summary = (from: number, to: number, open: boolean): WorkRun => {
    const members: string[] | null = open ? null : [];
    const run = { key: chain[from].key, open, members: members ?? NO_MEMBERS, tools: 0, shell: 0, thinking: 0, failed: 0 };
    for (let k = from; k < to; k += 1) {
      const f = chain[k];
      run[f.kind] += 1;
      if (f.failed) run.failed += 1;
      members?.push(f.key);
    }
    return run;
  };
  // Fold chain[from, to) away, up to (endT, endI) exclusive.
  const foldRun = (from: number, to: number, endT: number, endI: number): void => {
    const first = chain[from];
    const run = summary(from, to, false);
    for (let t = first.t; t <= endT && t < turns.length; t += 1) {
      const last = turns[t].items.length - 1;
      const hi = t === endT ? endI - 1 : last;
      if (t === first.t) touch(t).spans.push({ from: first.i, to: hi, run });
      else if (hi === last) touch(t).covered = true;
      else if (hi >= 0) touch(t).spans.push({ from: 0, to: hi, run: null });
    }
  };
  const flush = (endT: number, endI: number): void => {
    const n = chain.length;
    let p = 0;
    while (p < n) {
      const f = chain[p];
      if (openRuns.has(f.key)) {
        if (n - p >= 2) touch(f.t).spans.push({ from: f.i, to: f.i - 1, run: summary(p, n, true) });
        break;
      }
      if (!f.folded) {
        p += 1;
        continue;
      }
      let q = p + 1;
      while (q < n && chain[q].folded && !openRuns.has(chain[q].key)) q += 1;
      if (q - p >= 2) foldRun(p, q, q < n ? chain[q].t : endT, q < n ? chain[q].i : endI);
      p = q;
    }
    chain.length = 0;
  };
  for (let t = 0; t < turns.length; t += 1) {
    const turn = turns[t];
    if (chain.length > 0 && (turn.id === breakAt || breaks?.has(turn.id))) flush(t - 1, turns[t - 1].items.length);
    const hitHere = activeKey !== null && activeKey.startsWith(`${turn.id}:`);
    for (let i = 0; i < turn.items.length; i += 1) {
      const item = turn.items[i];
      if (item.item === "TimeGap") continue;
      const kind = kindOf(turn, item);
      if (kind === "system") continue;
      if (!isWorkKind(kind)) {
        if (chain.length > 0) flush(t, i);
        continue;
      }
      const key = foldKey(turn.id, i, kind);
      const hit = hitHere && isActiveHit(activeKey, `${turn.id}:${i}`);
      chain.push({
        t,
        i,
        key,
        kind,
        failed: item.item === "ToolCall" && item.result?.is_error === true,
        folded: !hit && !effectiveOpen(kind, states, overrides.get(key)),
      });
    }
  }
  if (chain.length > 0) flush(turns.length, 0);
  return out.size === 0 ? NO_WORK : out;
}

/** Does the find's active key name this item (its text, its result preview or its raw result)? */
export function isActiveHit(activeKey: string | null, hitKey: string): boolean {
  return activeKey !== null && (activeKey === hitKey || activeKey.startsWith(`${hitKey}:`));
}

function sameRun(a: WorkRun | null, b: WorkRun | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  return (
    a.key === b.key &&
    a.open === b.open &&
    a.tools === b.tools &&
    a.shell === b.shell &&
    a.thinking === b.thinking &&
    a.failed === b.failed &&
    a.members.length === b.members.length &&
    a.members.every((k, i) => k === b.members[i])
  );
}

/** Would the two render the same? The list's rows are memoised on it, so an unchanged turn is not re-rendered. */
export function sameTurnWork(a: TurnWork | undefined, b: TurnWork | undefined): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  if (a.covered !== b.covered || a.spans.length !== b.spans.length) return false;
  return a.spans.every((s, i) => {
    const o = b.spans[i];
    return s.from === o.from && s.to === o.to && sameRun(s.run, o.run);
  });
}
