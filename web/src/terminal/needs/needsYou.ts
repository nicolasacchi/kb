// CONVNEED — what the terminal's bound session is waiting on, derived (never
// from terminal bytes) from the live-status row and the capture-scoped
// Conversation projection. Pure: no fetching, no DOM. Every string here is
// already scrubbed by the two reads it comes from; it is rendered as text.

import type { BlockedRequest } from "../../api/generated/BlockedRequest";
import type { ConvAsk } from "../../api/generated/ConvAsk";
import type { Conversation } from "../../api/generated/Conversation";
import type { LiveStatusRow } from "../../api/sessions";
import type { ConversationResult } from "../../api/sessions";
import { rowRequest } from "../../lib/liveRowWire";
import { askFacts, rowAsks } from "./askFacts";

export type NeedsKind = "question" | "plan" | "permission" | "attention";
/** `capture`: the captured question. `request`: the live row's pending request. `beat`: its bare reason. */
export type NeedsSource = "capture" | "request" | "beat" | "none";

export interface NeedsYou {
  kind: NeedsKind;
  text: string;
  options: string[];
  tool?: string;
  /** ASKTODO: the subagent that asks, when the hook named it. */
  askedBy?: string;
  source: NeedsSource;
  sinceUnix?: number;
  lastLine?: string;
  /** kb cannot tell whether it still stands. */
  unsure?: true;
  /** Questions that wait behind this one. */
  more?: number;
}

export const GENERIC_NEEDS_TEXT = "Waiting for you";

/** What kind of answer is wanted, in words. */
export const NEEDS_KIND_LABEL: Readonly<Record<NeedsKind, string>> = {
  question: "Question",
  plan: "Plan approval",
  permission: "Permission",
  attention: "Needs you",
};

/** The verb after a count of terminals: "1 needs you", "2 need you". */
export function needWord(n: number): "needs you" | "need you" {
  return n === 1 ? "needs you" : "need you";
}

// eslint-disable-next-line no-control-regex
const BREAKS_RE = /[\s\u0000-\u001f\u007f-\u009f]+/g;

/** The pending request in one trimmed line, worded as the terminal's list row words it; undefined when it has no text. */
export function requestLine(r: BlockedRequest | undefined): string | undefined {
  return nonEmpty(r?.summary?.replace(BREAKS_RE, " ")) ?? nonEmpty(r?.question?.replace(BREAKS_RE, " "));
}

/** ASKTODO: "Asked by <name> (<tool>)". */
export function askedByLine(name: string, tool: string | undefined): string {
  return tool ? `Asked by ${name} (${tool})` : `Asked by ${name}`;
}

/** The capture's mtime from `capture_gen` (`{mtime_unix}-{turns_total}`); null when unparsable. */
export function captureMtime(gen: string): number | null {
  const m = /^(\d+)-\d+$/.exec(gen);
  if (!m) return null;
  const n = Number(m[1]);
  return Number.isSafeInteger(n) ? n : null;
}

function nonEmpty(s: string | undefined): string | undefined {
  const t = s?.trim();
  return t ? t : undefined;
}

/** The tools whose dialog is a question or a plan review: they name themselves, and ask for no permission. */
const ASKING_TOOLS: ReadonlySet<string> = new Set(["AskUserQuestion", "ExitPlanMode", "ask", "plan_review"]);

/** PERMCARD: the row asks for a permission, and says for which tool or that it is one. Such a question has the one card. */
export function asksPermission(row: LiveStatusRow): boolean {
  const request = rowRequest(row);
  if (request) return request.kind === "permission";
  const tool = nonEmpty(row.blocked_tool);
  return tool !== undefined && !ASKING_TOOLS.has(tool);
}

/**
 * The question of the last turn that has no answer yet, only when the capture is at least as new as the block:
 * an older one cannot know what raised it. An unparsable `capture_gen` or an unknown block time gives none.
 */
export function pendingAsk(conv: Conversation | null | undefined, blockedSince: number | undefined): { rowId: string; ask: ConvAsk } | null {
  if (!conv || typeof blockedSince !== "number") return null;
  const mtime = captureMtime(conv.capture_gen);
  if (mtime === null || mtime < blockedSince) return null;
  const last = conv.rows[conv.rows.length - 1];
  const ask = last?.asks.find((a) => a.pending);
  return last !== undefined && ask !== undefined && nonEmpty(ask.q) ? { rowId: last.id, ask } : null;
}

/**
 * What the live row says is asked is a permission, or a subagent's: the captured question of the main thread is
 * another one.
 */
function rulesOutCapture(row: LiveStatusRow, request: BlockedRequest | undefined): boolean {
  if (request) return request.kind === "permission" || request.asked_by !== undefined;
  const tool = nonEmpty(row.blocked_tool);
  return tool !== undefined && !ASKING_TOOLS.has(tool);
}

/** The captured turn that asks what the live row says is asked now; null when there is none in the capture. */
export function pendingTurn(row: LiveStatusRow | null | undefined, conv: Conversation | null | undefined): { rowId: string; ask: ConvAsk } | null {
  if (!rowAsks(row) || rulesOutCapture(row, rowRequest(row))) return null;
  return pendingAsk(conv, row.blocked_since_unix);
}

/**
 * The one derivation of "needs you": the bar, the Now tab, the live list and the panel's own region all read this.
 */
export function deriveNeeds(
  row: LiveStatusRow | null | undefined,
  conv: ConversationResult | undefined,
): NeedsYou | null {
  if (!rowAsks(row)) return null;
  const request = rowRequest(row);
  const tool = nonEmpty(row.blocked_tool) ?? request?.tool;
  const reason = nonEmpty(row.detail_reason);
  const lastLine = nonEmpty(row.last_line);
  const since = row.blocked_since_unix;
  const { unsure, more } = askFacts(row);
  const base = {
    ...(tool ? { tool } : {}),
    ...(since !== undefined ? { sinceUnix: since } : {}),
    ...(unsure ? { unsure: true as const } : {}),
    ...(more > 0 ? { more } : {}),
  };

  // (a) the pending question of a capture that can know it.
  const turn = pendingTurn(row, conv?.kind === "ok" ? conv.conversation : null);
  if (turn !== null) {
    return {
      kind: turn.ask.kind === "plan" ? "plan" : "question",
      text: turn.ask.q,
      options: turn.ask.options,
      source: "capture",
      ...base,
    };
  }

  const kind: NeedsKind =
    request?.kind ??
    (tool !== undefined && ASKING_TOOLS.has(tool)
      ? tool === "ExitPlanMode" || tool === "plan_review"
        ? "plan"
        : "question"
      : tool || reason
        ? "permission"
        : "attention");
  // A captured question (above) is the main thread's: only what follows names a subagent.
  const who = request?.asked_by ? { askedBy: request.asked_by } : {};
  // (b) the request the block itself carried: known at once, until a capture brings the full question.
  const asked = requestLine(request);
  if (asked) {
    return {
      kind,
      text: asked,
      options: request?.options ?? [],
      source: "request",
      ...base,
      ...who,
      ...(lastLine ? { lastLine } : {}),
    };
  }
  if (reason) {
    return { kind, text: reason, options: [], source: "beat", ...base, ...who, ...(lastLine ? { lastLine } : {}) };
  }
  return {
    kind,
    text: GENERIC_NEEDS_TEXT,
    options: [],
    source: "none",
    ...base,
    ...who,
    ...(lastLine ? { lastLine } : {}),
  };
}

/**
 * PHONEMIN: the identity of one ask, for "dismiss this one only". The runtime has no ask id, so it is
 * derived from what names the block: the session, when it started waiting, its kind and its text.
 * A new block (or a new question) changes the key and shows the strip again.
 */
export function needsKey(n: NeedsYou, sid: string): string {
  return `${sid}|${n.sinceUnix ?? ""}|${n.kind}|${n.text}`;
}

/** The first non-empty line of `text`, for the one-line collapsed strip. */
export function firstLine(text: string): string {
  for (const l of text.split(/\r?\n/)) {
    const t = l.trim();
    if (t) return t;
  }
  return "";
}
