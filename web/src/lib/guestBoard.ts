// GSPA1 — the Guests board's pure derivations and copy. Everything the board
// says in words lives here so it can be tested without a render. Nothing here
// scores or ranks anything: counts and sentences over what the daemon sent.
//
// Words: "key" (never "grant" or "token") in visible text, "corpus", "paused",
// "refused". Never "online": a key is not a connection, it has a last call.

import type {
  GuestAccessRow,
  GuestActRow,
  GuestGrant,
  GuestOverview,
  GuestPauseMark,
} from "../api/guest";
import { displayName } from "../terminal/files/displayName";
import { compactDate } from "./time";

export const NOT_ADMITTED_TEXT = "Resume needs this browser session; a token-authenticated client cannot widen access.";
export const PAUSE_CAPTION = "Stops new calls now. It does not recall what already left.";
export const EDGE_WARNING_TEXT =
  "An operator credential reached the guest Host: the proxy in front of it is injecting your bearer. Fix the edge rule.";
export const GLOBAL_PAUSE_CARD_TEXT = "Paused for every key. Lift it with Resume all.";

/** A machine word from the daemon as a sentence; an unknown word is shown as it is (made safe). */
export function pauseWhyText(why: string): string {
  switch (why) {
    case "manual":
      return "stopped by hand";
    case "budget-bytes":
      return "daily data budget reached";
    case "budget-docs":
      return "daily document budget reached";
    default:
      return displayName(why);
  }
}

/** Who paused it, as the card says it: "paused by the daemon: daily document budget reached". */
export function pauseLine(mark: GuestPauseMark): string {
  const who = mark.by === "daemon" ? "the daemon" : displayName(mark.by);
  return `paused by ${who}: ${pauseWhyText(mark.why)}`;
}

/** Which door an act came through, as words. */
export function viaText(via: string): string {
  switch (via) {
    case "spa":
      return "on the board";
    case "api":
      return "by a script";
    case "guest":
      return "by the key itself";
    case "daemon":
      return "by the daemon";
    default:
      return displayName(via);
  }
}

// ---- time words ----

/** "just now", "3 min ago", "5 h ago", "2 days ago". */
export function agoText(unix: number, nowMs: number): string {
  const diff = Math.max(0, Math.floor(nowMs / 1000) - unix);
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} min ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)} h ago`;
  const d = Math.floor(diff / 86400);
  return d === 1 ? "1 day ago" : `${d} days ago`;
}

/** "in 12 days", "in 3 hours", "in 5 min", "in under a minute". */
export function inText(unix: number, nowMs: number): string {
  const diff = Math.floor(unix - nowMs / 1000);
  if (diff < 60) return "in under a minute";
  if (diff < 3600) return `in ${Math.floor(diff / 60)} min`;
  if (diff < 86400) {
    const h = Math.floor(diff / 3600);
    return h === 1 ? "in 1 hour" : `in ${h} hours`;
  }
  const d = Math.floor(diff / 86400);
  return d === 1 ? "in 1 day" : `in ${d} days`;
}

export function dateText(unix: number, nowMs: number): string {
  return compactDate(unix, nowMs);
}

export function bytesText(n: number): string {
  const trim = (x: number) => x.toFixed(1).replace(/\.0$/, "");
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${trim(n / 1024)} KB`;
  if (n < 1024 * 1024 * 1024) return `${trim(n / (1024 * 1024))} MB`;
  return `${trim(n / (1024 * 1024 * 1024))} GB`;
}

/** A meter's fill, 0 to 100. A cap of zero reads full as soon as anything was used. */
export function meterPct(used: number, cap: number): number {
  if (cap <= 0) return used > 0 ? 100 : 0;
  return Math.max(0, Math.min(100, Math.round((used / cap) * 100)));
}

// ---- keys ----

export type GrantChip = "live" | "paused" | "expired" | "revoked" | "not yet";

export function grantChip(g: GuestGrant): GrantChip {
  if (g.state === "not-yet") return "not yet";
  if (g.state !== "live") return g.state;
  return g.effective_paused ? "paused" : "live";
}

function rank(g: GuestGrant): number {
  const c = grantChip(g);
  if (c === "live") return 0;
  if (c === "paused") return 1;
  return 2;
}

/** Live keys first, then paused, then ended; the daemon's order inside each group. */
export function orderGrants(grants: readonly GuestGrant[]): GuestGrant[] {
  return grants
    .map((g, i) => ({ g, i }))
    .sort((a, b) => rank(a.g) - rank(b.g) || a.i - b.i)
    .map((x) => x.g);
}

export interface ReachRow {
  name: string;
  reaches: boolean;
  /** Why a corpus the key names cannot be reached; null when it can. */
  why: string | null;
}

/** The corpora a key names: reachable ones, the blocked ones with the daemon's reason, the rest "not in the ceiling". */
export function reachRows(g: GuestGrant, blocked: readonly { kb: string; why: string }[]): ReachRow[] {
  return g.kbs.granted.map((name) => {
    if (g.kbs.effective.includes(name)) return { name, reaches: true, why: null };
    const b = blocked.find((x) => x.kb === name);
    if (g.kbs.blocked.includes(name) || b) return { name, reaches: false, why: b ? displayName(b.why) : "blocked" };
    return { name, reaches: false, why: "not in the ceiling" };
  });
}

export function lastCallText(g: GuestGrant, floor: number | null, nowMs: number): string {
  if (g.last_call_at !== null) return `last call ${agoText(g.last_call_at, nowMs)}`;
  if (floor !== null) return `no calls since the log began ${dateText(floor, nowMs)}`;
  return "no calls recorded yet";
}

export function endsText(g: GuestGrant, nowMs: number): string {
  switch (g.state) {
    case "live":
      return `${dateText(g.expires, nowMs)}, ${inText(g.expires, nowMs)}`;
    case "expired":
      return `ended ${dateText(g.expires, nowMs)}`;
    case "revoked":
      return "revoked: the key no longer works";
    default:
      return `starts ${dateText(g.created, nowMs)}`;
  }
}

/** The revoke line, only for an id that is 8 lowercase hex (the shape the daemon mints). */
export function revokeCommand(id: string): string | null {
  return /^[0-9a-f]{8}$/.test(id) ? `kb guest revoke ${id}` : null;
}

/** The issue line for the empty state, prefilled with the real ceiling when every name is a plain corpus name. */
export function issueCommand(ceiling: readonly string[]): string {
  const plain = ceiling.length > 0 && ceiling.every((n) => /^[A-Za-z0-9._-]+$/.test(n));
  return `kb guest issue --label <name> --kb ${plain ? ceiling.join(",") : "a,b"}`;
}

export type CardControlKind = "pause" | "resume" | "none";

export interface CardControl {
  kind: CardControlKind;
  disabled: boolean;
  /** Why the button is disabled, or null. */
  caption: string | null;
}

/**
 * Which button a key's card carries. Resume is the only widening control: disabled with its caption when this
 * browser session is not admitted, and disabled with another caption when the key is paused by something a
 * per-key resume does not lift (the global pause, an unreadable ledger).
 */
export function cardControl(g: GuestGrant, overview: Pick<GuestOverview, "ledger_unreadable">, admitted: boolean): CardControl {
  if (g.state !== "live") return { kind: "none", disabled: true, caption: null };
  if (overview.ledger_unreadable !== null) {
    return { kind: "resume", disabled: true, caption: "The record of pauses cannot be read." };
  }
  if (g.paused !== null) {
    return admitted
      ? { kind: "resume", disabled: false, caption: null }
      : { kind: "resume", disabled: true, caption: NOT_ADMITTED_TEXT };
  }
  if (g.effective_paused) return { kind: "resume", disabled: true, caption: GLOBAL_PAUSE_CARD_TEXT };
  return { kind: "pause", disabled: false, caption: null };
}

// ---- the refused-traffic notice ----

export function refusedNotice(p: GuestOverview["preauth"], nowMs: number): string | null {
  if (p.failures + p.throttled + p.dead_presentations === 0) return null;
  return `${p.failures} refused, ${p.throttled} throttled, ${p.dead_presentations} with a dead key, since ${dateText(p.since, nowMs)}`;
}

// ---- the activity feed ----

export const CALL_VERBS = ["identity", "search", "list", "read", "outline", "drops"] as const;
export const ACT_KINDS = [
  "paused",
  "resumed",
  "grant-appeared",
  "grant-changed",
  "grant-revoked",
  "store-denied",
  "store-ok",
  "ceiling-changed",
  "drop-submitted",
  "drop-withdrawn",
  "drop-promoted",
  "drop-rejected",
  "drop-restored",
] as const;

/** One row of the Calls feed after consecutive reads of one document are folded together. */
export interface CallRun {
  /** The newest row of the run. */
  row: GuestAccessRow;
  count: number;
  bytes_out: number;
  /** The oldest row's time. */
  oldest_at: number;
}

function sameRead(a: GuestAccessRow, b: GuestAccessRow): boolean {
  return (
    a.verb === "read" &&
    b.verb === "read" &&
    a.grant === b.grant &&
    a.kb !== undefined &&
    a.doc !== undefined &&
    a.kb === b.kb &&
    a.doc === b.doc &&
    a.status === b.status
  );
}

/** Newest-first rows in, newest-first runs out: consecutive reads of one document by one key become one row with a count. */
export function collapseCalls(rows: readonly GuestAccessRow[]): CallRun[] {
  const out: CallRun[] = [];
  for (const row of rows) {
    const last = out[out.length - 1];
    if (last && sameRead(last.row, row)) {
      last.count += 1;
      last.bytes_out += row.bytes_out;
      last.oldest_at = row.at;
    } else {
      out.push({ row, count: 1, bytes_out: row.bytes_out, oldest_at: row.at });
    }
  }
  return out;
}

/** How many rows the log has gained since the feed was loaded; never negative, zero when either head is unknown. */
export function newerCount(overviewHead: number | null | undefined, feedHead: number | null | undefined): number {
  if (overviewHead == null || feedHead == null) return 0;
  return Math.max(0, overviewHead - feedHead);
}

/** The words for a call's target: `corpus/document`, the corpus alone, or nothing. */
export function callTarget(row: GuestAccessRow): string {
  if (row.kb === undefined) return "";
  const doc = row.rel ?? row.doc;
  return doc === undefined ? displayName(row.kb) : `${displayName(row.kb)}/${displayName(doc)}`;
}

/** What a search row says about its query when the text itself is not shown (withheld, or a probe). */
export function notKeptText(qLen: number | undefined): string {
  return qLen === undefined ? "a search" : `a query of ${qLen} characters (not kept)`;
}

/** A status as the row shows it: the number, plus the daemon's stable code on a refusal. */
export function statusText(row: GuestAccessRow): string {
  return row.code ? `${row.status} ${displayName(row.code)}` : String(row.status);
}

export function isRefusal(row: GuestAccessRow): boolean {
  return row.status >= 400;
}

/** One acts row as a plain sentence. `labelOf` turns a key id into its label (or leaves the id). */
export function actSentence(row: GuestActRow, labelOf: (grantId: string) => string): string {
  const keyName = (id: string | undefined): string => (id === undefined || id === "*" ? "every key" : labelOf(id));
  const who = row.via === "guest" ? `the key ${labelOf(row.by)}` : row.by === "daemon" ? "the daemon" : displayName(row.by);
  let text: string;
  switch (row.kind) {
    case "paused":
      text = `${who} paused ${keyName(row.grant)}`;
      break;
    case "resumed":
      text = `${who} resumed ${keyName(row.grant)}`;
      break;
    case "grant-appeared":
      text = `A key appeared: ${row.label !== undefined ? displayName(row.label) : keyName(row.grant)}`;
      break;
    case "grant-changed":
      text = `A key changed: ${keyName(row.grant)}`;
      break;
    case "grant-revoked":
      text = `A key was revoked: ${keyName(row.grant)}`;
      break;
    case "store-denied":
      text = "The key store could not be read";
      break;
    case "store-ok":
      text = "The key store can be read again";
      break;
    case "ceiling-changed":
      text = "The corpora a key can reach were changed in the config";
      break;
    case "drop-submitted":
      text = `${who} filed a drop`;
      break;
    case "drop-withdrawn":
      text = `${who} withdrew a drop`;
      break;
    case "drop-promoted":
      text = `${who} promoted a drop`;
      break;
    case "drop-rejected":
      text = `${who} rejected a drop`;
      break;
    case "drop-restored":
      text = `${who} restored a drop`;
      break;
    default:
      text = `An act this board does not know: ${displayName(row.kind)}`;
  }
  const extra: string[] = [];
  if (row.why) extra.push(pauseWhyText(row.why));
  if (row.via !== "guest" && row.via !== "daemon") extra.push(viaText(row.via));
  return extra.length > 0 ? `${text} (${extra.join(", ")})` : text;
}
