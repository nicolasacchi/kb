// GSPA1 — the Guests board's pure derivations and copy. Everything the board
// says in words lives here so it can be tested without a render. Nothing here
// scores or ranks anything: counts and sentences over what the daemon sent.
//
// Words: "key" (never "grant" or "token") in visible text, "corpus", "paused",
// "refused". Never "online": a key is not a connection, it has a last call.

import type {
  GuestAccessRow,
  GuestActRow,
  GuestDrop,
  GuestDropGrantState,
  GuestGrant,
  GuestOverview,
  GuestPauseMark,
  GuestPromoteTarget,
  GuestSessionsTier,
  GuestUnfinishedPromote,
} from "../api/guest";
import { displayName } from "../terminal/files/displayName";
import { compactDate } from "./time";

// Characters that draw as nothing (or as a blank) and that `displayName` does not catch: the soft hyphen, the
// combining grapheme joiner, the Hangul and Khmer fillers, the Mongolian vowel separator, the Hangul blank.
const HIDDEN = /[\u00ad\u034f\u115f\u1160\u17b4\u17b5\u180e\u3164\uffa0]/gu;

/**
 * Every string the board prints that did not come from the board itself (a label, a query, a reason, a name the
 * daemon sent) goes through here: control characters, every bidi control and the characters that draw as nothing
 * are shown as a visible `\u{...}` escape, so two keys can never look alike and a name cannot reorder a sentence.
 */
export function cleanText(s: string): string {
  return displayName(s).replace(HIDDEN, (c) => `\\u{${(c.codePointAt(0) ?? 0).toString(16)}}`);
}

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
      return cleanText(why);
  }
}

/** Who paused it, as the card says it: "paused by the daemon: daily document budget reached". */
export function pauseLine(mark: GuestPauseMark): string {
  const who = mark.by === "daemon" ? "the daemon" : cleanText(mark.by);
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
      return cleanText(via);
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

/**
 * The order of the cards for ONE visit. `previous` is the ids already on screen: they keep their places (a key
 * that is gone is dropped), and a key seen for the first time goes after them, in the live, paused, ended order.
 * The first call, with nothing on screen, is exactly `orderGrants`. A key's state never moves its card, so a
 * button the operator aimed at stays under the finger: a guest that spends its own budget cannot reshuffle the page.
 */
export function keepOrder(previous: readonly string[], grants: readonly GuestGrant[]): { ids: string[]; grants: GuestGrant[] } {
  const byId = new Map(grants.map((g) => [g.id, g] as const));
  const kept = previous.filter((id) => byId.has(id));
  const seen = new Set(kept);
  const added = orderGrants(grants.filter((g) => !seen.has(g.id))).map((g) => g.id);
  const ids = [...kept, ...added];
  return { ids, grants: ids.map((id) => byId.get(id) as GuestGrant) };
}

/** A key's name for a button or a filter: its cleaned label, and its id too when another key has the same label. */
export function keyTitle(g: GuestGrant, all: readonly GuestGrant[]): string {
  const label = cleanText(g.label);
  const twin = all.some((o) => o.id !== g.id && cleanText(o.label) === label);
  return twin ? `${label} (${cleanText(g.id)})` : label;
}

/** Turns a key id into its cleaned name (with its id when labels repeat); an id that is not a key is shown cleaned. */
export function labelResolver(grants: readonly GuestGrant[]): (id: string) => string {
  const names = new Map(grants.map((g) => [g.id, keyTitle(g, grants)] as const));
  return (id) => names.get(id) ?? cleanText(id);
}

/** Whether the daily budget numbers are real (the budget aggregate was built) and whether the call log was readable. */
export function budgetKnown(o: Pick<GuestOverview, "budget_built">): boolean {
  return o.budget_built;
}
export function callsKnown(o: Pick<GuestOverview, "head_seq">): boolean {
  return o.head_seq.access !== null;
}

/** "2 drops wait for you". */
export function dropsWaitText(n: number): string {
  return n === 1 ? "1 drop waits for you" : `${n} drops wait for you`;
}

export interface ReachRow {
  name: string;
  reaches: boolean;
  /** Why a corpus the key names cannot be reached; null when it can. */
  why: string | null;
}

/** The corpora a key names: reachable ones, and every other one with the reason in the daemon's own `blocked` list. */
export function reachRows(g: GuestGrant, blocked: readonly { kb: string; why: string }[]): ReachRow[] {
  return g.kbs.granted.map((name) => {
    if (g.kbs.effective.includes(name)) return { name, reaches: true, why: null };
    const b = blocked.find((x) => x.kb === name);
    return { name, reaches: false, why: b ? cleanText(b.why) : "the daemon gave no reason" };
  });
}

export const CALLS_UNKNOWN_TEXT = "not known: the call log cannot be read";

export function lastCallText(g: GuestGrant, floor: number | null, nowMs: number, known = true): string {
  if (!known) return CALLS_UNKNOWN_TEXT;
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

// ---- GSESSUI: the right to follow sessions in progress ----

/** The projects the tier lists, cleaned; empty when the tier has the feature off, lists none, or the daemon is older. */
export function sessionProjects(t: GuestSessionsTier | undefined): string[] {
  if (t === undefined || !t.enabled || !Array.isArray(t.projects)) return [];
  return t.projects.map((p) => cleanText(p));
}

export interface SessionsReach {
  /** `warn` is the widest statement a key can carry; `quiet` is a right that reaches nothing. */
  tone: "warn" | "quiet";
  text: string;
}

/** The one line on a key's card about sessions, or null when the key does not have the right (or the daemon is older). */
export function sessionsReach(g: Pick<GuestGrant, "sessions">, tier: GuestSessionsTier | undefined): SessionsReach | null {
  if (g.sessions !== true) return null;
  const names = sessionProjects(tier);
  if (names.length === 0) return { tone: "quiet", text: "Allowed to follow sessions, but no project is listed." };
  return { tone: "warn", text: `Your sessions in progress: ${names.join(", ")}. It reads the whole conversation.` };
}

/** The tier header's line, only while the tier lists at least one project. */
export function sessionsTierLine(tier: GuestSessionsTier | undefined): string | null {
  const names = sessionProjects(tier);
  return names.length === 0 ? null : `Keys may be given your sessions in progress in: ${names.join(", ")}.`;
}

/** The setup hint under the issue command: the flag and the two halves of the sentence around it. */
export const SESSIONS_FLAG = "--sessions";
export const SESSIONS_HINT_BEFORE = "Add ";
export const SESSIONS_HINT_AFTER = " to let the key follow your sessions in progress.";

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

export const CALL_VERBS = ["identity", "search", "list", "read", "outline", "drop", "drops", "withdraw", "sessions", "session", "unknown"] as const;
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

/** What the two filters show for each value: words, never the daemon's machine names. */
export const VERB_LABELS: Record<string, string> = {
  identity: "Identity",
  search: "Search",
  list: "List",
  read: "Read",
  outline: "Outline",
  drop: "File a drop",
  drops: "List its drops",
  withdraw: "Withdraw a drop",
  sessions: "List your sessions",
  session: "Read a session",
  unknown: "Unknown call",
};
export const ACT_LABELS: Record<string, string> = {
  paused: "Paused",
  resumed: "Resumed",
  "grant-appeared": "Key appeared",
  "grant-changed": "Key changed",
  "grant-revoked": "Key revoked",
  "store-denied": "Key store unreadable",
  "store-ok": "Key store readable again",
  "ceiling-changed": "Corpora changed in the config",
  "drop-submitted": "Drop filed",
  "drop-withdrawn": "Drop withdrawn",
  "drop-promoted": "Drop promoted",
  "drop-rejected": "Drop rejected",
  "drop-restored": "Drop restored",
};
export function filterLabel(view: "calls" | "decisions", value: string): string {
  return (view === "calls" ? VERB_LABELS : ACT_LABELS)[value] ?? cleanText(value);
}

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
  if (a.verb !== b.verb || (a.verb !== "read" && a.verb !== "session")) return false;
  // A document read names its corpus too; a session read is named by its id alone.
  const named = a.verb === "session" || (a.kb !== undefined && a.kb === b.kb);
  return named && a.grant === b.grant && a.doc !== undefined && a.doc === b.doc && a.net === b.net && a.status === b.status;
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
  return doc === undefined ? cleanText(row.kb) : `${cleanText(row.kb)}/${cleanText(doc)}`;
}

/** A session read's id as it is shown (first 8 characters, cleaned), and the app path of its page when the id is plain. */
export function sessionRef(row: GuestAccessRow): { project: string; short: string; href: string | null } | null {
  if (row.verb !== "session" || row.doc === undefined) return null;
  const short = cleanText(Array.from(row.doc).slice(0, 8).join(""));
  const project = row.rel === undefined ? "" : cleanText(row.rel);
  const href = /^[A-Za-z0-9_-]{1,128}$/.test(row.doc) ? `/sessions/${row.doc}` : null;
  return { project, short, href };
}

/**
 * What a search row says about its query when the text itself is not shown. A page whose text is NOT included
 * withheld it from this browser (the text may well be on disk); only a row without text on a page that DID include
 * it is a query the log did not keep.
 */
export function notKeptText(qLen: number | undefined, textIncluded = true): string {
  if (!textIncluded) {
    return qLen === undefined ? "a search (text not shown to this browser)" : `a query of ${qLen} characters (text not shown to this browser)`;
  }
  return qLen === undefined ? "a search" : `a query of ${qLen} characters (not kept)`;
}

/** A status as the row shows it: the number, plus the daemon's stable code on a refusal. */
export function statusText(row: GuestAccessRow): string {
  return row.code ? `${row.status} ${cleanText(row.code)}` : String(row.status);
}

export function isRefusal(row: GuestAccessRow): boolean {
  return row.status >= 400;
}

/** One acts row as a plain sentence. `labelOf` turns a key id into its label (or leaves the id). */
export function actSentence(row: GuestActRow, labelOf: (grantId: string) => string): string {
  const keyName = (id: string | undefined): string => (id === undefined || id === "*" ? "every key" : cleanText(labelOf(id)));
  const who = row.via === "guest" ? `the key ${cleanText(labelOf(row.by))}` : row.by === "daemon" ? "the daemon" : cleanText(row.by);
  let text: string;
  switch (row.kind) {
    case "paused":
      text = `${who} paused ${keyName(row.grant)}`;
      break;
    case "resumed":
      text = `${who} resumed ${keyName(row.grant)}`;
      break;
    case "grant-appeared":
      text = `A key appeared: ${row.label !== undefined ? cleanText(row.label) : keyName(row.grant)}`;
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
      text = `An act this board does not know: ${cleanText(row.kind)}`;
  }
  const extra: string[] = [];
  if (row.why) extra.push(pauseWhyText(row.why));
  if (row.via !== "guest" && row.via !== "daemon") extra.push(viaText(row.via));
  return extra.length > 0 ? `${text} (${extra.join(", ")})` : text;
}

// ---- GSPA2: the drops -----------------------------------------------------------------------------------------

/** The caption of a widening control (Promote, Resume, Restore) when this browser session is not admitted. */
export const notAdmittedText = (verb: string): string =>
  `${verb} needs this browser session; a token-authenticated client cannot widen access.`;
export const NOT_ADMITTED_PROMOTE_TEXT = notAdmittedText("Promote");
export const NOT_ADMITTED_RESTORE_TEXT = notAdmittedText("Restore");

export const DROP_CHANGED_TEXT = "This drop changed since you opened it. Look again.";
export const DROP_TEXT_HIDDEN_TEXT = "text not shown to this browser";
export const REJECT_REASON_CAPTION = "The agent can read this reason.";
export const PROMOTE_CONSEQUENCE_TEXT = "From then on it is ordinary text of this corpus: your agents will read it.";
/** The daemon deletes the text of a rejected or withdrawn drop this long after the decision. */
export const DROP_BODY_KEPT_SECONDS = 30 * 86400;
export const DROP_TAGS_MAX = 8;

/**
 * A drop's body as the operator reads it: line breaks and tabs stay, every other control, bidi and invisible
 * character is shown as a visible `\u{...}` escape (`cleanText`). The result is for the eye only; the request
 * names the drop by id and by the hash of the stored text, never by this string.
 */
export function cleanBody(s: string): string {
  return s
    .split(/(\n|\t)/)
    .map((part) => (part === "\n" || part === "\t" ? part : cleanText(part)))
    .join("");
}

/** Which links of other boundaries can already read a corpus a drop would be promoted into, as one sentence. */
export function dropAudienceLine(readableBy: readonly string[]): string | null {
  if (readableBy.length === 0) return null;
  const names = readableBy.map((r) => (r === "reader" ? "reader links" : r === "guest" ? "guest keys" : cleanText(r)));
  return `This corpus is also open to ${names.join(" and to ")}: whoever holds one will be able to read this text.`;
}

/** Where a promote writes, in words: the folder of the corpus the daemon chose. */
export function dropFolderLine(t: Pick<GuestPromoteTarget, "kb" | "capture_dir">): string {
  return `It will be written to the folder ${cleanText(t.capture_dir)} of ${cleanText(t.kb)}.`;
}

/** The operator's own tags from a comma-separated field: trimmed, empty ones dropped, at most `DROP_TAGS_MAX`. */
export function parseDropTags(input: string): { tags: string[]; tooMany: boolean } {
  const all = input
    .split(",")
    .map((t) => t.trim())
    .filter((t) => t !== "");
  return { tags: all.slice(0, DROP_TAGS_MAX), tooMany: all.length > DROP_TAGS_MAX };
}

/** What an earlier promote that did not finish left behind, and what the operator can do about it. */
export function unfinishedText(u: GuestUnfinishedPromote): string {
  return `An earlier promote wrote this text to ${cleanText(u.kb)}/${cleanText(u.rel)} and did not finish. Promote it there to finish, or delete that file.`;
}

/** The order of the Waiting rows for ONE visit: every id already on screen keeps its place, new ones go last, oldest first. */
export function keepDropOrder(previous: readonly string[], fresh: readonly GuestDrop[]): string[] {
  const seen = new Set(previous);
  const added = fresh
    .filter((d) => !seen.has(d.id))
    .slice()
    .sort((a, b) => a.created - b.created || (a.id < b.id ? -1 : a.id > b.id ? 1 : 0))
    .map((d) => d.id);
  return [...previous, ...added];
}

/** What the daemon says about the key that filed a drop, when it is not simply live. */
export function dropKeyNote(s: GuestDropGrantState): string | null {
  switch (s) {
    case "revoked":
      return "This key was revoked after it filed this.";
    case "expired":
      return "This key has expired since it filed this.";
    case "not-yet":
      return "This key is not valid yet.";
    case "unknown":
      return "The daemon no longer knows this key.";
    default:
      return null;
  }
}

/** A decided drop has its text for this long after the decision; after that it cannot be restored. */
export function restorable(d: Pick<GuestDrop, "state" | "decided">, nowMs: number): boolean {
  if (d.state !== "rejected" || d.decided === null) return false;
  return Math.floor(nowMs / 1000) - d.decided.at < DROP_BODY_KEPT_SECONDS;
}

/** The first line of a decided drop: what was decided, who decided it, and through which door. */
export function decidedText(d: Pick<GuestDrop, "state" | "decided" | "rejected_via_api">, nowMs: number): string {
  const at = d.decided === null ? "" : ` ${agoText(d.decided.at, nowMs)}`;
  if (d.state === "withdrawn") return `Withdrawn by the agent${at}`;
  const by = d.decided === null ? "" : ` by ${cleanText(d.decided.by)}`;
  if (d.state === "promoted") return `Promoted${at}${by}`;
  if (d.state === "rejected") {
    return `Rejected${at}${by}${d.rejected_via_api ? " from a script, not from this page" : ""}`;
  }
  return `Pending${at}`;
}

/**
 * The ids a newest-first list shows for ONE visit. `shown` is what is on screen, `fresh` what the daemon reports
 * now. An id never leaves `shown`; one the list gained BELOW the last shown id (an older page was loaded) is
 * appended; one gained above it (a newer decision) is only counted, so nothing slides under the pointer until the
 * operator asks for it. An empty `shown` takes `fresh` whole: there is nothing to move yet.
 */
export function mergeFrozen(shown: readonly string[], fresh: readonly string[]): { shown: string[]; newer: number } {
  if (shown.length === 0) return { shown: [...fresh], newer: 0 };
  const known = new Set(shown);
  let last = -1;
  fresh.forEach((id, i) => {
    if (known.has(id)) last = i;
  });
  const older = fresh.slice(last + 1).filter((id) => !known.has(id));
  const newer = fresh.slice(0, last + 1).filter((id) => !known.has(id)).length;
  return { shown: [...shown, ...older], newer };
}

// ---- GSPA2 review round ----------------------------------------------------------------------------------------

/** Words of the review round. */
export const LOCKED_GONE_TEXT = "That corpus can no longer take drops. Delete the file named above, then reject or promote elsewhere.";
export const DROPS_DENIED_TEXT = "The daemon would not show the drops to this browser.";
export const PREVIEW_TOO_LARGE_TEXT = "This text is too large to preview. Read the source.";
export const PREVIEW_FAILED_TEXT = "Preview unavailable for this text. Read the source.";

/** A preview is only drawn for text up to this size, this many lines, and this deep a run of nesting markers on a line. */
export const PREVIEW_MAX_BYTES = 64 * 1024;
export const PREVIEW_MAX_LINES = 2000;
export const PREVIEW_MAX_NESTING = 200;

/** The length of `s` in UTF-8 bytes, without allocating a buffer. */
function utf8Length(s: string): number {
  let n = 0;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) n += 1;
    else if (c < 0x800) n += 2;
    else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
      n += 4;
      i += 1;
    } else n += 3;
  }
  return n;
}

/**
 * How deeply a line asks the Markdown parser to nest: the block-quote marks and list bullets at its start, plus one
 * for every two columns of indentation in front of a bullet. Stops counting once it is past `limit`.
 */
export function nestingMarkers(line: string, limit: number = PREVIEW_MAX_NESTING): number {
  let n = 0;
  let i = 0;
  let columns = 0;
  for (;;) {
    while (i < line.length && (line[i] === " " || line[i] === "\t")) {
      columns += line[i] === "\t" ? 4 : 1;
      i++;
    }
    const c = line[i];
    const next = line[i + 1];
    if (c === ">") {
      n++;
      columns = 0;
      i++;
    } else if ((c === "-" || c === "*" || c === "+") && (next === " " || next === "\t")) {
      n += 1 + Math.floor(columns / 2);
      columns = 0;
      i += 2;
    } else if (c !== undefined && c >= "0" && c <= "9") {
      let j = i;
      while (j < line.length && line[j] >= "0" && line[j] <= "9") j++;
      if ((line[j] === "." || line[j] === ")") && line[j + 1] === " ") {
        n += 1 + Math.floor(columns / 2);
        columns = 0;
        i = j + 2;
      } else return n;
    } else return n;
    if (n > limit) return n;
  }
}

/**
 * Whether a body is too big for the Preview to be drawn at all (the Markdown renderer is recursive over the tree
 * and a guest chooses its depth and width): over 64 KiB, over 2,000 lines, or a line that nests more than 200
 * deep. `null` means it may be drawn. The Source view has no such bound.
 */
export function previewRefusal(source: string): "too-large" | null {
  if (utf8Length(source) > PREVIEW_MAX_BYTES) return "too-large";
  let lines = 1;
  let start = 0;
  for (let i = 0; i <= source.length; i++) {
    if (i < source.length && source[i] !== "\n") continue;
    if (nestingMarkers(source.slice(start, i)) > PREVIEW_MAX_NESTING) return "too-large";
    start = i + 1;
    if (i < source.length) lines += 1;
    if (lines > PREVIEW_MAX_LINES) return "too-large";
  }
  return null;
}

/** What a mark (an outcome line, a "waiting again" line) has seen of the daemon's list so far in one visit. */
export interface MarkMemo {
  /** Ids the daemon's list was seen WITHOUT, after they were marked. */
  settled: Set<string>;
  /** Ids the daemon's list holds again after that: the mark is a thing of the past. */
  forgotten: Set<string>;
}

export const newMarkMemo = (): MarkMemo => ({ settled: new Set(), forgotten: new Set() });

/** A new decision on `id`: whatever the memo knew of an earlier one is over. */
export function remark(memo: MarkMemo, id: string): void {
  memo.settled.delete(id);
  memo.forgotten.delete(id);
}

/**
 * Which marked ids still stand. What a row says follows the DAEMON, not a memory of the visit: a mark ("rejected",
 * "waiting for you again") stands while the daemon's list does not hold the id. A list that has not caught up with
 * the decision yet still holds it, so a mark stands until the list has been seen WITHOUT the id; once it was, and
 * the list holds the id again (a Restore, a second decision), the mark is forgotten for good.
 */
export function standingMarks(marked: Iterable<string>, present: ReadonlySet<string>, memo: MarkMemo): Set<string> {
  const out = new Set<string>();
  for (const id of marked) {
    if (memo.forgotten.has(id)) continue;
    if (!present.has(id)) {
      memo.settled.add(id);
      out.add(id);
    } else if (memo.settled.has(id)) {
      memo.forgotten.add(id);
    } else {
      out.add(id);
    }
  }
  return out;
}
