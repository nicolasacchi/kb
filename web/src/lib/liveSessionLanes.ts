// LSC-4 — the live-sessions cockpit's pure bucketing/ordering/honesty logic
// (design docs/research/kb-live-sessions-cockpit-2026-08.html §3 "two axes,
// not three buckets" + §7 "the human interface"). Kept separate from
// sessions.tsx (already ~2000 lines) so the logic gets direct unit coverage
// without mounting the whole route — the `CodeRefsSection.tsx` pure-helper
// precedent (DCB W1.D.R #3).
//
// kb-core's `derive_state` returns SIX `LiveState` values; the operator
// asked for THREE lanes. Design §3 is explicit that the three lanes are a
// RENDERING of the "who holds the ball" axis — the second axis (how long
// since it moved) never flips a lane, it only decorates:
//
//   working, stalled          -> IN PROGRESS. A `stalled` row stays here
//                                with a doubt marker, never demoted to
//                                waiting — "the transcript says the agent
//                                has the turn, and silence is not evidence
//                                to the contrary" (§3).
//   waiting, cold              -> WAITING ON YOU. `cold` is the SAME axis
//                                (human still holds the ball) just older
//                                than a working day's patience — folding it
//                                into this lane (rather than hiding it, or
//                                inventing a fourth lane the operator never
//                                asked for) keeps "longest wait first"
//                                honest: a session that's sat on the
//                                operator for 9 hours IS the "you are the
//                                bottleneck" case, not one to bury.
//   waiting + background agents -> RESUMING ON THEIR OWN (AH7). Only a
//                                `waiting` row whose turn_end reported
//                                background AGENTS still running; the
//                                session wakes itself when they report
//                                back. `cold` never resumes, a shell-only
//                                row stays in WAITING (captioned).
//   finished, presumed_ended   -> FINISHED. `presumed_ended` is an
//                                INFERENCE (no end signal fired; the lease
//                                just expired with nothing landing) and
//                                must never read as an observed end — see
//                                `liveHonestyKind` below, which every
//                                presumed_ended row also trips (design §6:
//                                "source"/"confidence" are the mechanism by
//                                which this feature avoids the earlier
//                                prototype's central failure").

import type { LiveStatusRow } from "../api/sessions";
import { relativeAge } from "./time";

export type LiveLanes = {
  /// OL IDEA1 — agent rows blocked on the operator (a permission prompt or
  /// a question): a `blocked` row in working|stalled lives HERE and only
  /// here, longest-blocked first. Same lane-as-presentation rule as the
  /// other three: no new state, the flag on an agent-held row.
  blocked: LiveStatusRow[];
  inProgress: LiveStatusRow[];
  waiting: LiveStatusRow[];
  /// AH7 — waiting rows with background agents still running. In neither
  /// `waiting` nor the Header chip's count.
  resuming: LiveStatusRow[];
  /// Capped at `cap` (default `FINISHED_LANE_CAP`) — the day-buckets below
  /// the Now band already list full history; this lane is "what just
  /// happened", not a second history view.
  finished: LiveStatusRow[];
  /// The finished/presumed_ended count BEFORE capping, so the UI can say
  /// "showing N of M" instead of silently truncating.
  finishedTotal: number;
};

/// The Now band deliberately does not dump every cold-finished session —
/// the day-buckets below already list full history (task brief, "do not
/// dump every cold session here … cap it, and say in the UI that it is
/// capped").
export const FINISHED_LANE_CAP = 5;

/// Bucket + order a `live-status` row set into the three Now-band lanes.
/// Pure, deterministic, `now`-independent (ordering is by `since_unix`, not
/// by a live-ticking age) — the elapsed-timer DISPLAY is a client concern
/// (`useNowTick`), never a reason to re-sort.
export function bucketLiveSessions(
  rows: readonly LiveStatusRow[],
  cap: number = FINISHED_LANE_CAP,
): LiveLanes {
  const blocked: LiveStatusRow[] = [];
  const inProgress: LiveStatusRow[] = [];
  const waiting: LiveStatusRow[] = [];
  const resuming: LiveStatusRow[] = [];
  const finished: LiveStatusRow[] = [];
  for (const r of rows) {
    switch (r.state) {
      case "working":
      case "stalled":
        // A blocked row is the operator's to unblock, not "in progress".
        // `presumed_ended` stays in finished below: 8 h of silence ends
        // the claim, as for any agent row.
        if (r.blocked === true) blocked.push(r);
        else inProgress.push(r);
        break;
      case "waiting":
        if (isResuming(r)) resuming.push(r);
        else waiting.push(r);
        break;
      case "cold":
        waiting.push(r);
        break;
      case "finished":
      case "presumed_ended":
        finished.push(r);
        break;
    }
  }
  // Longest-blocked first (the oldest block is the one costing the most).
  blocked.sort((a, b) => blockedSince(a) - blockedSince(b));
  // Most-recently-active first: largest since_unix (the most recent
  // instant) sorts first.
  inProgress.sort((a, b) => b.since_unix - a.since_unix);
  // Longest-wait-first: smallest since_unix (the OLDEST instant — "you've
  // been sitting on this the longest") sorts first. Design §7: "that is the
  // 'you are the bottleneck' signal."
  waiting.sort((a, b) => a.since_unix - b.since_unix);
  resuming.sort((a, b) => a.since_unix - b.since_unix);
  // Newest-first.
  finished.sort((a, b) => b.since_unix - a.since_unix);
  return {
    blocked,
    inProgress,
    waiting,
    resuming,
    finished: finished.slice(0, cap),
    finishedTotal: finished.length,
  };
}

/// AH7 — a `waiting` row whose turn_end reported background AGENTS still
/// running: the harness will wake the session itself. Shells never count.
export function isResuming(row: Pick<LiveStatusRow, "state" | "background">): boolean {
  return row.state === "waiting" && (row.background?.agent ?? 0) > 0;
}

/// BGDONE — how long a turn that left background agents running is not called
/// finished. A harness that never wakes would otherwise tell nobody.
export const AGENTS_WAIT_SECS = 3600;

/// BGDONE — whether the end of this turn is not yet news: background agents
/// still work and the report is less than [`AGENTS_WAIT_SECS`] old. Every
/// "finished" mark, list and notice asks this.
export function awaitsAgents(
  row: Pick<LiveStatusRow, "state" | "background" | "since_unix">,
  nowUnix: number,
): boolean {
  return isResuming(row) && nowUnix - row.since_unix < AGENTS_WAIT_SECS;
}

/// AH7 — tooltip for the background caption.
export const BACKGROUND_TITLE =
  "Work the harness reported still running when the turn ended (counts only). A background agent wakes the session when it reports back; a background shell may never do so.";

/// AH7 — `2 agents running · resumes on its own`. `null` when no background
/// work was reported. Only agents earn "resumes on its own".
export function backgroundLabel(row: Pick<LiveStatusRow, "background">): string | null {
  const b = row.background;
  if (!b) return null;
  const plural = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
  const parts: string[] = [];
  if (b.agent > 0) parts.push(`${plural(b.agent, "agent", "agents")} running`);
  if (b.shell > 0) parts.push(plural(b.shell, "background shell", "background shells"));
  if (b.other > 0) parts.push(plural(b.other, "other background task", "other background tasks"));
  if (parts.length === 0) return null;
  if (b.agent > 0) parts.push("resumes on its own");
  return parts.join(" · ");
}

/// How many sessions are waiting on the operator right now — the Header
/// chip's count and the WAITING lane's row count are the SAME number by
/// construction (both read off `bucketLiveSessions`; never a second,
/// independently-computed count that could disagree with the lane itself).
export function waitingCount(rows: readonly LiveStatusRow[]): number {
  return bucketLiveSessions(rows).waiting.length;
}

/// Unix seconds a row has been blocked since: the beat that raised the
/// flag, else the row's own last-activity instant (an older daemon sends no
/// `blocked_since_unix`).
export function blockedSince(
  row: Pick<LiveStatusRow, "blocked_since_unix" | "since_unix">,
): number {
  return row.blocked_since_unix ?? row.since_unix;
}

/// How many sessions are blocked on the operator right now — the Header
/// chip and the "Needs you" lane read the same `bucketLiveSessions` output.
export function blockedCount(rows: readonly LiveStatusRow[]): number {
  return bucketLiveSessions(rows).blocked.length;
}

/// The one-line "what is it waiting for": `permission: <tool>` when the hook
/// named one, else Claude's own (trimmed) reason text, else `needs you`.
export function blockedLabel(
  row: Pick<LiveStatusRow, "blocked_tool" | "detail_reason">,
): string {
  if (row.blocked_tool) return `permission: ${row.blocked_tool}`;
  const reason = row.detail_reason?.trim();
  return reason ? reason : "needs you";
}

/// CT-E3's honest-staleness idiom (`docs/architecture-invariants.md` §CT-E3
/// precedent, `CodeRefsSection.tsx`'s `CodeFreshness`), applied to a live
/// row: `presumed` confidence, or a `capture`-sourced row (Tier-0 — a
/// daemon-restart rebuild from landed captures, design §6), MUST be
/// visually marked, never rendered indistinguishably from a hook-observed
/// row. `null` for an ordinary observed/hook row — no badge, nothing to
/// say.
export type LiveHonestyKind = "presumed" | "capture";

export function liveHonestyKind(
  row: Pick<LiveStatusRow, "confidence" | "source">,
): LiveHonestyKind | null {
  // `presumed` is the stronger caveat (the daemon is guessing at the STATE
  // itself, not just working from a slower signal) — a row can be both
  // capture-sourced AND presumed, so check it first.
  if (row.confidence === "presumed") return "presumed";
  if (row.source === "capture") return "capture";
  return null;
}

export function liveHonestyLabel(kind: LiveHonestyKind): string {
  return kind === "presumed" ? "presumed" : "as of last capture";
}

export function liveHonestyTitle(kind: LiveHonestyKind): string {
  return kind === "presumed"
    ? "presumed — no beat or capture confirms this state yet (a fresh daemon boot, or the lease expired with nothing landing since)"
    : "learned from the last landed capture, not a live signal — the daemon has no beat on record for this session";
}

/// `cold` decorates a WAITING row (folded into that lane above) with an
/// honest "this has sat a while" marker — distinct from the presumed/
/// capture source-honesty badge above, which is about HOW we know, not how
/// LONG it's been true.
export function isLongWait(row: Pick<LiveStatusRow, "state">): boolean {
  return row.state === "cold";
}

export const STALLED_LABEL = "stalled?";
export const STALLED_TITLE =
  "the agent still holds the turn, but this is well past any plausible single tool call — silence is not evidence it's actually waiting on you";

/// `stalled` decorates an IN-PROGRESS row: the agent still holds the turn
/// (never demoted to waiting — design §3), but its lease is well past any
/// plausible single tool call. A doubt marker, not a state change.
export function isStalled(row: Pick<LiveStatusRow, "state">): boolean {
  return row.state === "stalled";
}

/// `presumed_ended` decorates a FINISHED row: no `SessionEnd`/end-of-turn
/// signal fired — the lease simply expired with nothing landing. An
/// inference, never rendered as an observed end.
export function isPresumedEnded(row: Pick<LiveStatusRow, "state">): boolean {
  return row.state === "presumed_ended";
}

/// OL IDEA4 — the tooltip for the `last:` evidence chip. Started is not
/// running: kb hears tool STARTS, never ends.
export const LAST_TOOL_TITLE =
  "The most recent tool this session started that kb heard about (name only, never its arguments). Started is not running: the process may have died mid-call.";

/// `last: Bash · 38m` — the name of the last tool the session started and
/// how long ago, or `null` when either wire field is missing. Display only:
/// bucketing and ordering above never read these fields.
export function lastToolLabel(
  row: Pick<LiveStatusRow, "last_tool" | "last_tool_at">,
  nowMs: number,
): string | null {
  if (!row.last_tool || row.last_tool_at == null) return null;
  return `last: ${row.last_tool} · ${relativeAge(row.last_tool_at, nowMs)}`;
}

// ---- GLANCE3: the folder view ------------------------------------------------------------------------------
//
// "By folder" is a second RENDERING of the same rows: it reuses `bucketLiveSessions`' bucketing rules (a
// blocked working row is the operator's, `cold` is a waiting row, `presumed_ended` ends a row) and adds only a
// grouping key and an order. Pure and `now`-independent, like the lanes: the ticking age is a display concern.

/// Finished rows shown per folder before a "show more" disclosure.
export const FOLDER_FINISHED_CAP = 3;

export const UNKNOWN_FOLDER_LABEL = "Unknown folder";

export type FolderGroup = {
  /// Stable React key: the full cwd when the row carried one, else `name:<project>`; `""` for the unknown group.
  key: string;
  /// The folder's basename (the unknown group's label is `UNKNOWN_FOLDER_LABEL`).
  label: string;
  /// The parent path segment, set only when another group has the same label.
  parent?: string;
  unknown: boolean;
  /// Every row, ordered (blocked, working/stalled, waiting, cold, finished, presumed ended).
  rows: LiveStatusRow[];
  /// How many of the trailing `finished` rows sit past the per-group cap (`rows.slice(0, rows.length - hiddenFinished)` is the default view).
  hiddenFinished: number;
  blocked: number;
  working: number;
  idle: number;
};

export type FolderGrouping = {
  groups: FolderGroup[];
  /// True when some group merged two or more rows keyed by basename alone (a non-loopback reader has no full
  /// cwd), so same-named checkouts may be folded together: the page says so.
  mergedByName: boolean;
};

function basenameOf(path: string): string {
  const parts = path.split("/").filter(Boolean);
  return parts.length > 0 ? parts[parts.length - 1] : "";
}

function parentOf(path: string): string {
  const parts = path.split("/").filter(Boolean);
  return parts.length > 1 ? parts[parts.length - 2] : "";
}

/// A full path carries a slash; a scrubbed (non-loopback) `cwd` is a basename already.
function hasFullCwd(row: Pick<LiveStatusRow, "cwd">): boolean {
  return typeof row.cwd === "string" && row.cwd.includes("/") && basenameOf(row.cwd) !== "";
}

function folderLabelOf(row: Pick<LiveStatusRow, "project" | "cwd">): string {
  // Not the project: that is one word for every working copy of a repository.
  return basenameOf(row.cwd ?? "") || row.project || row.cwd || "";
}

/// The order slot of a row inside its folder: lower sorts first. A presumed row keeps its own state's slot.
function rowRank(r: LiveStatusRow): number {
  switch (r.state) {
    case "working":
    case "stalled":
      return r.blocked === true ? 0 : 1;
    case "waiting":
      return 2;
    case "cold":
      return 3;
    case "finished":
      return 4;
    case "presumed_ended":
      return 5;
  }
}

function compareRows(a: LiveStatusRow, b: LiveStatusRow): number {
  const ra = rowRank(a);
  const rb = rowRank(b);
  if (ra !== rb) return ra - rb;
  if (ra === 0) return blockedSince(a) - blockedSince(b); // the oldest wait first
  if (ra === 2 || ra === 3) return a.since_unix - b.since_unix; // longest wait first, as the lane does
  return b.since_unix - a.since_unix; // most recent first
}

export function groupLiveByFolder(
  rows: readonly LiveStatusRow[],
  finishedCap: number = FOLDER_FINISHED_CAP,
): FolderGrouping {
  const byKey = new Map<string, { label: string; cwd?: string; unknown: boolean; rows: LiveStatusRow[] }>();
  for (const r of rows) {
    const label = folderLabelOf(r);
    const key = label === "" ? "" : hasFullCwd(r) ? (r.cwd as string) : `name:${label}`;
    let g = byKey.get(key);
    if (!g) {
      g = {
        label: label === "" ? UNKNOWN_FOLDER_LABEL : label,
        ...(hasFullCwd(r) ? { cwd: r.cwd } : {}),
        unknown: label === "",
        rows: [],
      };
      byKey.set(key, g);
    }
    g.rows.push(r);
  }
  const labelCount = new Map<string, number>();
  for (const g of byKey.values()) if (!g.unknown) labelCount.set(g.label, (labelCount.get(g.label) ?? 0) + 1);

  let mergedByName = false;
  const groups: FolderGroup[] = [];
  for (const [key, g] of byKey) {
    const sorted = [...g.rows].sort(compareRows);
    if (key.startsWith("name:") && sorted.length > 1) mergedByName = true;
    const lanes = bucketLiveSessions(sorted, Number.MAX_SAFE_INTEGER);
    let finishedSeen = 0;
    let hidden = 0;
    for (const r of sorted) {
      if (r.state === "finished" || r.state === "presumed_ended") {
        finishedSeen += 1;
        if (finishedSeen > finishedCap) hidden += 1;
      }
    }
    const collides = !g.unknown && (labelCount.get(g.label) ?? 0) > 1;
    const parent = collides && g.cwd ? parentOf(g.cwd) : "";
    groups.push({
      key,
      label: g.label,
      ...(parent ? { parent } : {}),
      unknown: g.unknown,
      rows: sorted,
      hiddenFinished: hidden,
      blocked: lanes.blocked.length,
      working: lanes.inProgress.length,
      idle: lanes.waiting.length,
    });
  }

  const newest = (g: FolderGroup) => g.rows.reduce((m, r) => Math.max(m, r.since_unix), 0);
  const oldestWait = (g: FolderGroup) =>
    g.rows.reduce((m, r) => (rowRank(r) === 0 ? Math.min(m, blockedSince(r)) : m), Number.MAX_SAFE_INTEGER);
  const tier = (g: FolderGroup) => (g.blocked > 0 ? 0 : g.working > 0 ? 1 : 2);
  groups.sort((a, b) => {
    if (a.unknown !== b.unknown) return a.unknown ? 1 : -1;
    const ta = tier(a);
    const tb = tier(b);
    if (ta !== tb) return ta - tb;
    if (ta === 0) {
      const d = oldestWait(a) - oldestWait(b);
      if (d !== 0) return d;
    } else {
      const d = newest(b) - newest(a);
      if (d !== 0) return d;
    }
    return a.label < b.label ? -1 : a.label > b.label ? 1 : a.key < b.key ? -1 : 1;
  });
  return { groups, mergedByName };
}

/// "N need you · M working · K idle": the counts come from the same bucketing as the Header chip (`blockedCount`
/// and the lanes), so they cannot disagree with it. Idle is waiting plus cold (the Header chip's `waitingCount`; resuming rows are not counted); finished rows are
/// not counted.
export function liveSummary(rows: readonly LiveStatusRow[]): { needYou: number; working: number; idle: number } {
  const lanes = bucketLiveSessions(rows);
  return {
    needYou: lanes.blocked.length,
    working: lanes.inProgress.length,
    idle: lanes.waiting.length,
  };
}

/// The label of a folder group including a collision's parent segment: `kb` or `work/kb`.
export function folderDisplayLabel(g: Pick<FolderGroup, "label" | "parent">): string {
  return g.parent ? `${g.parent}/${g.label}` : g.label;
}
