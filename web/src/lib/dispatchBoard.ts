// DISP14 — the Dispatch board's pure derivations. No React, no fetch: the
// ordering, the thread indent, the labels and the Needs-you list are all
// decided here so they can be pinned by plain unit tests.
//
// Everything is SURFACED, never scored: nothing below ranks an act by
// anything but time and thread structure, and no label says "verified".

import type { DispatchAct, DispatchKind, DispatchPolicy } from "../api/dispatch";

/** The kinds an act can be delivered as (the rest are the operator's own rows). */
const DELIVERABLE: readonly DispatchKind[] = ["start", "send", "answer", "ask", "resume", "reply"];

/** The thread indent never goes deeper than the ledger's own depth cap. */
export const MAX_INDENT = 3;

export function isDeliverable(a: Pick<DispatchAct, "kind">): boolean {
  return DELIVERABLE.includes(a.kind);
}

/** An act that waits for the operator's tap. */
export function isPending(a: Pick<DispatchAct, "kind" | "state">): boolean {
  return isDeliverable(a) && a.state === "pending-operator";
}

/** The rows the board lists: policy and rule rows are surfaced as toggles, not rows. */
export function isBoardRow(a: Pick<DispatchAct, "kind">): boolean {
  return a.kind !== "policy" && a.kind !== "rule";
}

/** The sender as shown: the stored label (never "verified") plus who. */
export function senderParts(a: DispatchAct): { label: "operator" | "claimed"; who: string } {
  const label = a.actor.label === "operator" ? "operator" : "claimed";
  if (a.actor.kind === "operator") return { label, who: a.actor.id || "operator" };
  const harness = a.actor.harness || "?";
  const id = a.actor.id || "?";
  return { label, who: `${harness} ${id}` };
}

/** The target as shown: harness, session id (or "new session") and the cwd basename. */
export function targetText(a: DispatchAct): string {
  const t = a.to;
  if (!t) return "-";
  const harness = t.harness || "?";
  let s = t.session_id ? `${harness} ${t.session_id}` : t.term_id ? `${harness} term ${t.term_id}` : `${harness} new session`;
  if (t.cwd_basename) s += ` (${t.cwd_basename})`;
  return s;
}

/** The state chip's tone: a colour class, never a verdict. */
export function stateTone(state: string): "pending" | "queued" | "live" | "done" | "bad" {
  if (state === "pending-operator") return "pending";
  if (state === "queued") return "queued";
  if (state === "delivered" || state === "seen") return "live";
  if (state === "replied") return "done";
  return "bad"; // refused:*, expired, cancelled, ended
}

/** Needs-you: the pending-operator acts, OLDEST first (the one waiting longest on top). */
export function needsYou(acts: readonly DispatchAct[]): DispatchAct[] {
  return acts
    .filter(isPending)
    .slice()
    .sort((a, b) => a.at - b.at || a.seq - b.seq);
}

export interface ThreadRow {
  act: DispatchAct;
  /** 0 for a root, up to {@link MAX_INDENT}. */
  indent: number;
}

/**
 * One row per act, grouped into threads. Threads sort by their newest member
 * (newest first); inside a thread the acts follow the parent chain (a child
 * under its parent, siblings oldest first) and indent by the stored depth,
 * capped. An act whose parent is not in the set (older than the page) starts a
 * thread of its own at its own indent.
 */
export function threadRows(acts: readonly DispatchAct[]): ThreadRow[] {
  const rows = acts.filter(isBoardRow);
  const byId = new Map(rows.map((a) => [a.id, a] as const));
  const kids = new Map<string, DispatchAct[]>();
  const tops: DispatchAct[] = [];
  for (const a of rows) {
    if (a.parent && byId.has(a.parent)) {
      const list = kids.get(a.parent) ?? [];
      list.push(a);
      kids.set(a.parent, list);
    } else {
      tops.push(a);
    }
  }
  for (const list of kids.values()) list.sort((x, y) => x.seq - y.seq);
  const newest = (a: DispatchAct): number => {
    let m = a.seq;
    for (const c of kids.get(a.id) ?? []) m = Math.max(m, newest(c));
    return m;
  };
  tops.sort((x, y) => newest(y) - newest(x));
  const out: ThreadRow[] = [];
  const walk = (a: DispatchAct, guard: number) => {
    out.push({ act: a, indent: Math.min(Math.max(a.depth, 0), MAX_INDENT) });
    if (guard > 16) return;
    for (const c of kids.get(a.id) ?? []) walk(c, guard + 1);
  };
  for (const t of tops) walk(t, 0);
  return out;
}

/** Whether a stop-chain on `root` would do anything: an undelivered act sits in the thread. */
export function chainStoppable(acts: readonly DispatchAct[], root: string): boolean {
  return acts.some(
    (a) => a.root === root && isDeliverable(a) && (a.state === "pending-operator" || a.state === "queued"),
  );
}

export interface SessionToggle {
  id: string;
  harness: string;
  handsOff: boolean;
}

/**
 * The sessions a per-session Hands-off toggle is offered for: every session
 * named as a sender or a target on the board (newest involvement first, capped)
 * plus every session already hands-off, whatever its age.
 */
export function sessionToggles(
  acts: readonly DispatchAct[],
  policy: DispatchPolicy | null,
  cap = 12,
): SessionToggle[] {
  const off = new Set(policy?.hands_off ?? []);
  const seen = new Map<string, SessionToggle>();
  const add = (id: string | undefined, harness: string) => {
    if (!id || seen.has(id)) return;
    seen.set(id, { id, harness, handsOff: off.has(id) });
  };
  const newestFirst = acts.slice().sort((a, b) => b.seq - a.seq);
  for (const a of newestFirst) {
    if (seen.size >= cap) break;
    if (a.actor.kind === "session") add(a.actor.id, a.actor.harness);
    add(a.to?.session_id, a.to?.harness ?? "");
  }
  for (const id of off) add(id, "");
  return [...seen.values()].sort((a, b) => Number(b.handsOff) - Number(a.handsOff) || a.id.localeCompare(b.id));
}

/** Merge acts from several reads: by id, newest copy of the same seq wins, newest first. */
export function mergeActs(...lists: readonly (readonly DispatchAct[])[]): DispatchAct[] {
  const byId = new Map<string, DispatchAct>();
  for (const list of lists) for (const a of list) byId.set(a.id, a);
  return [...byId.values()].sort((a, b) => b.seq - a.seq);
}
