// SUBAG - pure helpers for the Conversation view's subagent strip: the merge of the two served
// sources into cards, the transcript hrefs, where a card's turns are read from and the count texts.
// No React, no fetching.

import type { ChildRow, SubagentSummary } from "../../api/sessions";
import type { Turn } from "../../api/generated/Turn";

/** Where a card's transcript opens: the subagent's own session, or this session's sidecar text. */
export type SubagentOpen = { kind: "session"; sessionId: string } | { kind: "sidecar" };

export interface SubagentCard {
  /** `s:<session id>` for a child session; `a:<row index>:<agent_id>` for a sidecar row (`sidecarAgentId` reads it back). */
  key: string;
  name: string;
  toolCalls: number;
  errors: number;
  /** Known for a sidecar row only. */
  tokens: number | null;
  /** Known for a sidecar row only. */
  files: number | null;
  open: SubagentOpen;
}

/** A child session, as the session card's `children` lane lists it. */
export type SubagentChild = Pick<ChildRow, "session_id" | "display_name" | "tool_calls" | "error_count">;
/** A sidecar transcript, as `/view?fields=subagents` lists it. */
export type SubagentSidecar = Pick<SubagentSummary, "agent_id" | "files" | "tokens" | "tool_calls" | "errors">;

/** This session's own capture: the page a sidecar transcript opens on. */
export interface SidecarReader {
  kb: string;
  artifactId: string;
}

/** The key of a sidecar card: its row index (two rows may share a name), then the row's `agent_id` verbatim. */
const sidecarKey = (index: number, agentId: string): string => `a:${index}:${agentId}`;

const SIDECAR_KEY = /^a:\d+:([\s\S]*)$/;

/** The `agent_id` a sidecar card's key carries, verbatim; null for any other key. */
export function sidecarAgentId(key: string): string | null {
  return SIDECAR_KEY.exec(key)?.[1] ?? null;
}

/**
 * Where a card's turns are read from: the session whose capture holds the transcript and, for a
 * sidecar, the `agent_id` that names it there.
 */
export interface SubagentTurnsSource {
  sessionId: string;
  /** Null when the subagent is a session of its own (`sessionId` is then that session). */
  agent: string | null;
}

/**
 * A session card reads the subagent's own session. A sidecar card reads this session's capture, so
 * it has a source only while this session's id is known and its row has an `agent_id` to ask for.
 */
export function turnsSource(card: Pick<SubagentCard, "key" | "open">, parentSid: string | undefined): SubagentTurnsSource | null {
  if (card.open.kind === "session") return card.open.sessionId ? { sessionId: card.open.sessionId, agent: null } : null;
  const agent = sidecarAgentId(card.key);
  return parentSid && agent ? { sessionId: parentSid, agent } : null;
}

/**
 * One identity per card that survives a rows update: the session id, or the sidecar's `agent_id`.
 * A card's `key` carries its row index, which moves when a row is served before it, so anything
 * that must stay with the card (its place in the list, whether its turns are shown) hangs on this.
 * Sidecar rows that share an `agent_id` are told apart by their order among themselves.
 */
export function stableCardIds(cards: readonly Pick<SubagentCard, "key" | "open">[]): string[] {
  const seen = new Map<string, number>();
  return cards.map((c) => {
    const base = c.open.kind === "session" ? `s:${c.open.sessionId}` : `a:${sidecarAgentId(c.key) ?? c.key}`;
    const n = seen.get(base) ?? 0;
    seen.set(base, n + 1);
    return n === 0 ? base : `${base}\n${n}`;
  });
}

/**
 * What the row says about the subagent's stored transcript, as one string. The session's capture
 * generation does not move when only a sidecar's stored text changed; these figures do, so the
 * turns are held under them and read again when they differ.
 */
export function cardDigest(card: Pick<SubagentCard, "toolCalls" | "errors" | "tokens" | "files">): string {
  return `${card.toolCalls}.${card.errors}.${card.tokens ?? ""}.${card.files ?? ""}`;
}

/**
 * A sidecar's turns as the subagent's own conversation. Every stored line of a sidecar is marked
 * as a sidechain, which the turn list reads as "another agent's turn" and hides. Read on their own
 * they are the conversation itself, so the mark is cleared; an unmarked turn is returned as it is.
 */
export function ownTurns(turns: readonly Turn[]): Turn[] {
  return turns.map((t) => (t.sidechain ? { ...t, sidechain: false } : t));
}

/** The comparison form of a name: trimmed, case folded. Empty never matches. */
const fold = (name: string): string => name.trim().toLowerCase();

/**
 * Children first in their served order, then the sidecar rows no child claimed. A child and a
 * sidecar row with the same name are ONE card that opens the session: the session's own figures
 * win and the sidecar adds what a child row does not carry (tokens, files, and the error count
 * when the daemon sent none). Each sidecar row is claimed at most once.
 */
export function mergeSubagents(
  children: readonly SubagentChild[] | undefined,
  sidecars: readonly SubagentSidecar[] | undefined,
): SubagentCard[] {
  const side = sidecars ?? [];
  const claimed = new Set<number>();
  const byName = new Map<string, number[]>();
  side.forEach((s, i) => {
    const k = fold(s.agent_id);
    if (!k) return;
    const at = byName.get(k);
    if (at) at.push(i);
    else byName.set(k, [i]);
  });
  const cards: SubagentCard[] = [];
  for (const c of children ?? []) {
    const k = fold(c.display_name);
    const idx = k ? byName.get(k)?.find((i) => !claimed.has(i)) : undefined;
    const twin = idx === undefined ? undefined : side[idx];
    if (idx !== undefined) claimed.add(idx);
    cards.push({
      key: `s:${c.session_id}`,
      name: c.display_name.trim() || c.session_id,
      toolCalls: c.tool_calls,
      errors: c.error_count ?? twin?.errors ?? 0,
      tokens: twin ? twin.tokens : null,
      files: twin ? twin.files : null,
      open: { kind: "session", sessionId: c.session_id },
    });
  }
  side.forEach((s, i) => {
    if (claimed.has(i)) return;
    cards.push({
      key: sidecarKey(i, s.agent_id),
      name: s.agent_id.trim() || "subagent",
      toolCalls: s.tool_calls,
      errors: s.errors,
      tokens: s.tokens,
      files: s.files,
      open: { kind: "sidecar" },
    });
  });
  return cards;
}

/** The id of the raw session page's sidecar text block (`kb_core::sessions::SIDECAR_TEXT_BLOCK_ID`). */
export const SIDECAR_TEXT_ANCHOR = "kb-session-sidecar-text";

/** A subagent captured as a session of its own: that session's page (the form `convLinks` uses for a session id). */
export function sessionTranscriptHref(sessionId: string): string {
  return `/sessions/${encodeURIComponent(sessionId)}`;
}

/**
 * A sidecar transcript: the raw view of THIS session's own page at the sidecar text, the link the
 * session reader itself draws (`?raw=1#<anchor>`, session_render.rs), made absolute on `origin`
 * (the session artifact's own origin).
 */
export function sidecarTranscriptHref(origin: string): string {
  return `${origin}/?raw=1#${SIDECAR_TEXT_ANCHOR}`;
}

/** 1234567 -> "1.2M", 45200 -> "45k": the sessions list's token form. */
export function compactCount(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}k`;
  return String(n);
}

/** "1 tool call", "3 tool calls". */
export function countLabel(n: number, noun: string): string {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}
