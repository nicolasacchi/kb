// v0.14 S5 — client for /api/sessions/*. The /sessions SPA route and
// the atlas-overlay (S7) both consume these. All calls are
// best-effort: a daemon hiccup logs + returns an empty payload so a
// transient miss doesn't surface as a hard UI failure. The list itself is the
// exception (`fetchSessionsPage`).

import { currentDaemonBase } from "./base";
import { ApiError } from "./client";
// Wire types are the generated ts-rs bindings (routes/sessions.rs is
// the source of truth; `just types` regenerates).
import type { SessionRow } from "./generated/SessionRow";
import type { SessionsListResponse } from "./generated/SessionsListResponse";
import type { SessionDetail } from "./generated/SessionDetail";
import type { SessionEvidenceOut } from "./generated/SessionEvidenceOut";
import type { SessionCheckOut } from "./generated/SessionCheckOut";
import type { EvidenceVerdict } from "./generated/EvidenceVerdict";
import type { SessionMemoryHit } from "./generated/SessionMemoryHit";
import type { SessionMemoriesResponse } from "./generated/SessionMemoriesResponse";
import type { SessionRecallHit } from "./generated/SessionRecallHit";
import type { SessionRecallsResponse } from "./generated/SessionRecallsResponse";
import type { TouchesConfidence } from "./generated/TouchesConfidence";
import type { TouchesResponse } from "./generated/TouchesResponse";
import type { FolderOut } from "./generated/FolderOut";
import type { SessionFoldersResponse } from "./generated/SessionFoldersResponse";
import type { SessionFileOut } from "./generated/SessionFileOut";
import type { SessionFilesResponse } from "./generated/SessionFilesResponse";
import type { ArtifactSessionOut } from "./generated/ArtifactSessionOut";
import type { WrittenBy } from "./generated/WrittenBy";
import type { ArtifactSessionsResponse } from "./generated/ArtifactSessionsResponse";
import type { DecisionOut } from "./generated/DecisionOut";
import type { SessionDecisionsResponse } from "./generated/SessionDecisionsResponse";
import type { CommitOut } from "./generated/CommitOut";
import type { SessionCommitsResponse } from "./generated/SessionCommitsResponse";
// Cross-harness handoff (omp ⇄ Claude Code): the brief a NEW session of the
// other harness receives as its first prompt, and the lineage link a session
// carries once such a brief was pasted into it.
import type { HandoffOut } from "./generated/HandoffOut";
import type { SessionLink } from "./generated/SessionLink";
import type { SaveNote } from "./generated/SaveNote";
// MI-W4.6 — the provenance thread's 3rd hop: per-commit touched-file
// staleness.
import type { TouchedFileOut } from "./generated/TouchedFileOut";
import type { CommitFilesResponse } from "./generated/CommitFilesResponse";
import type { ThreadOut } from "./generated/ThreadOut";
import type { ThreadsResponse } from "./generated/ThreadsResponse";
import type { SaveThreadResponse } from "./generated/SaveThreadResponse";
// R2/R4/R5 — episodic-memory surfaces.
import type { WhyResponse } from "./generated/WhyResponse";
import type { WhySessionOut } from "./generated/WhySessionOut";
import type { SessionResearchResponse } from "./generated/SessionResearchResponse";
import type { ResearchOut } from "./generated/ResearchOut";
import type { SessionCommentsResponse } from "./generated/SessionCommentsResponse";
import type { SessionCommentArtifactOut } from "./generated/SessionCommentArtifactOut";
import type { SessionCommentOut } from "./generated/SessionCommentOut";
import type { RaisedCommentOut } from "./generated/RaisedCommentOut";
// A-w2 (wave-1 wire-don't-build) — R9's funnel + research-rollup endpoints
// shipped server-side with no SPA caller; these are the fetchers.
import type { FunnelResponse } from "./generated/FunnelResponse";
import type { FunnelStageOut } from "./generated/FunnelStageOut";
import type { ResearchRollupResponse } from "./generated/ResearchRollupResponse";
import type { ResearchRollupFolderOut } from "./generated/ResearchRollupFolderOut";
import type { ResearchRollupOut } from "./generated/ResearchRollupOut";
// W3.A — the projects facet + the by-artifact join + two-lane search.
import type { ProjectOut } from "./generated/ProjectOut";
import type { Conversation } from "./generated/Conversation";
import type { ConvFind } from "./generated/ConvFind";
import type { SessionStats } from "./generated/SessionStats";
import type { SessionsProjectsResponse } from "./generated/SessionsProjectsResponse";
import type { ByArtifactResponse } from "./generated/ByArtifactResponse";
import type { RecollectSessionOut } from "./generated/RecollectSessionOut";
import type { RecollectResponse } from "./generated/RecollectResponse";
// W3.E/S5 — `?turn=N` resolution: the outline projection of `/view`.
import type { OutlineRow } from "./generated/OutlineRow";
import type { SessionViewResponse } from "./generated/SessionViewResponse";
import type { Turn } from "./generated/Turn";
// W6 (moonshots M4) — the project ledger.
import type { LedgerResponse } from "./generated/LedgerResponse";
import type { LedgerDayOut } from "./generated/LedgerDayOut";
import type { LedgerSessionOut } from "./generated/LedgerSessionOut";
import type { LedgerCommitOut } from "./generated/LedgerCommitOut";
import type { LedgerTotalsOut } from "./generated/LedgerTotalsOut";
import type { LiveState } from "./generated/LiveState";
import type { Holder } from "./generated/Holder";
import type { Confidence } from "./generated/Confidence";

export type {
  SessionRow,
  SessionsListResponse,
  SessionDetail,
  SessionEvidenceOut,
  SessionCheckOut,
  EvidenceVerdict,
  SessionMemoryHit,
  SessionMemoriesResponse,
  SessionRecallHit,
  SessionRecallsResponse,
  TouchesConfidence,
  TouchesResponse,
  FolderOut,
  SessionFoldersResponse,
  SessionFileOut,
  SessionFilesResponse,
  ArtifactSessionOut,
  ArtifactSessionsResponse,
  WrittenBy,
  DecisionOut,
  SessionDecisionsResponse,
  CommitOut,
  SessionCommitsResponse,
  TouchedFileOut,
  CommitFilesResponse,
  ThreadOut,
  ThreadsResponse,
  SaveThreadResponse,
  WhyResponse,
  WhySessionOut,
  SessionResearchResponse,
  ResearchOut,
  SessionCommentsResponse,
  SessionCommentArtifactOut,
  SessionCommentOut,
  RaisedCommentOut,
  FunnelResponse,
  FunnelStageOut,
  ResearchRollupResponse,
  ResearchRollupFolderOut,
  ResearchRollupOut,
  ProjectOut,
  SessionsProjectsResponse,
  ByArtifactResponse,
  RecollectSessionOut,
  RecollectResponse,
  OutlineRow,
  SessionViewResponse,
  LedgerResponse,
  LedgerDayOut,
  LedgerSessionOut,
  LedgerCommitOut,
  LedgerTotalsOut,
};

async function jsonOrEmpty<T>(r: Response, fallback: T): Promise<T> {
  if (!r.ok) {
    if (r.status === 404) return fallback;
    console.warn(`[sessions] ${r.url}: ${r.status} ${r.statusText}`);
    return fallback;
  }
  try {
    return (await r.json()) as T;
  } catch (e) {
    console.warn(`[sessions] ${r.url}: bad JSON`, e);
    return fallback;
  }
}

export async function fetchSessions(
  signal?: AbortSignal,
): Promise<SessionRow[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions`, {
    headers: { Accept: "application/json" },
    signal,
  });
  const body = await jsonOrEmpty<SessionsListResponse>(r, { sessions: [] });
  return body.sessions;
}

/// T5 — paginated variant. Used by the /sessions view when the user
/// scrolls to the bottom of the list; the daemon returns at most
/// `limit` rows + a `next_cursor` (`started_at` of the last row)
/// for the follow-up call. An answer that is neither rows nor a 404 throws: an
/// empty list would read as "no sessions yet".
export async function fetchSessionsPage(
  opts: {
    cursor?: number;
    cursor_id?: string;
    limit?: number;
    folder?: string;
    q?: string;
    /// W3.A — the id of a project card or a raw `project_key` (`?project=`).
    project?: string;
    /// W3.A/S1 — csv over `trivial|routine|substantive`.
    substance?: string;
    /// W5/I — csv over the closed harness set
    /// (claude|codex|opencode|grok|omp). OK1: an unknown token 400s.
    harness?: string;
    /// A4 — `tree=flat` shows subagent children as their own rows; the
    /// collapsed default (omitted) hides them under their root. Sent only
    /// when flat so the default request is byte-identical to pre-A4.
    tree?: "collapsed" | "flat";
  } = {},
  signal?: AbortSignal,
): Promise<SessionsListResponse> {
  const params = new URLSearchParams();
  if (opts.cursor !== undefined) params.set("cursor", String(opts.cursor));
  if (opts.cursor_id !== undefined) params.set("cursor_id", opts.cursor_id);
  if (opts.limit !== undefined) params.set("limit", String(opts.limit));
  if (opts.folder) params.set("folder", opts.folder);
  if (opts.q) params.set("q", opts.q);
  if (opts.project) params.set("project", opts.project);
  if (opts.substance) params.set("substance", opts.substance);
  if (opts.harness) params.set("harness", opts.harness);
  if (opts.tree === "flat") params.set("tree", "flat");
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok && r.status !== 404) throw new ApiError(`${r.status} ${r.statusText}`.trim(), r.status);
  return jsonOrEmpty<SessionsListResponse>(r, { sessions: [] });
}
// A4 — `kb-session-card/1` (`GET /api/sessions/{sid}/card`) + paged
// children (`…/children`). A3 shipped these as plain serde structs in
// `kb_core::sessions::card` with NO ts-rs output, so there are no
// generated bindings to import. The types below are transcribed
// field-for-field from that module (same serde names, `Option` ->
// optional, `u64`/`u32`/`i64` -> `number`), cross-checked against A3's
// HTTP contract tests; the enum vocabularies reuse the generated types
// (`EvidenceVerdict`, `LiveState`, `Holder`,
// `Confidence`) instead of re-declaring them.

export type SessionCard = {
  schema: string,
  session_id: string,
  kb: string,
  artifact_id: string,
  /// FUWEBOPEN — present (true) ONLY on a live-only card: the live registry
  /// knows the session from hook beats but no capture row exists yet (the
  /// first capture lands at the end of the first turn). `kb`/`artifact_id`
  /// are then empty strings and every capture-backed lane is
  /// `available: false`. OMITTED when false (a missing key means "capture
  /// backed").
  capture_pending?: boolean,
  text: string,
  summary: SummaryLane,
  outcome: OutcomeLane,
  files: FilesLane,
  decisions: DecisionsLane,
  commits: CommitsLane,
  research: ResearchLane,
  comments: CommentsLane,
  readings: ReadingsLane,
  memory: MemoryLane,
  live: LiveLane,
  slate: SlateLane,
  children: ChildrenLane,
  terminal: TerminalLane,
  /// DISP14 — dispatch counts for this session; additive, absent from an
  /// older daemon. Counts and one flag only (no text of any act).
  control?: ControlLane,
  /// STATSX4 — additive; absent from an older daemon.
  stats?: StatsLane,
};

/// STATSX4 — the deterministic per-session figures over the newest capture
/// (`stats` is the generated `SessionStats`). Surfaced, never scored;
/// `cost_usd` inside it is harness-reported or null, never estimated.
export type StatsLane = {
  available: boolean,
  reason?: string,
  model?: string,
  stats?: SessionStats,
};

export type SummaryLane = {
  available: boolean,
  reason?: string,
  title?: string,
  display_name: string,
  harness: string,
  project_slug?: string,
  substance?: string,
  active_secs: number,
  started_at: number,
  ended_at: number,
  segment_chain: string[],
  root_session_id?: string,
  parent_session_id?: string,
  child_total: number,
  resume: string,
  /// Handoff lineage — both OMITTED from the JSON when empty (a missing
  /// field means "none").
  continued_from?: SessionLink,
  continued_in?: SessionLink[],
};

export type OutcomeLane = {
  available: boolean,
  reason?: string,
  last_assistant_text?: string,
  verdict: EvidenceVerdict,
  checks: SessionCheckOut[],
  not_committed: NotCommitted | null,
};

export type NotCommitted = {
  files: string[],
  commits_considered: number,
  commits_total: number,
  capped: boolean,
  unresolved_commits: number,
  caption?: string,
};

export type FileItem = {
  path: string,
  action: string,
  via_subagent: boolean,
};

export type FilesLane = {
  available: boolean,
  reason?: string,
  files: FileItem[],
  total: number,
  read: number,
  edited: number,
  wrote: number,
  /// Documents of a corpus the session wrote or edited, first 20. Absent from
  /// an older daemon.
  documents?: { kb: string, source_relative: string, title: string, action: string }[],
  documents_total?: number,
};

export type DecisionItem = {
  kind: string,
  prompt: string,
  answer?: string,
};

export type DecisionsLane = {
  available: boolean,
  reason?: string,
  decisions: DecisionItem[],
  total: number,
};

export type CommitItem = {
  kind: string,
  sha?: string,
  subject?: string,
  resolved: boolean,
};

export type CommitsLane = {
  available: boolean,
  reason?: string,
  commits: CommitItem[],
  total: number,
};

export type ResearchItem = {
  kind: string,
  query: string,
};

export type ResearchLane = {
  available: boolean,
  reason?: string,
  kind_counts: Record<string, number>,
  items: ResearchItem[],
  total: number,
};

export type CommentItem = {
  comment_id: string,
  kb: string,
  artifact_id: string,
  title?: string,
  author: string,
  user?: string,
  body: string,
  file_label: string,
  created_at: number,
  status: string,
  touched: boolean,
};

export type CommentsLane = {
  available: boolean,
  reason?: string,
  open_count: number,
  raised_count: number,
  open: CommentItem[],
  raised: CommentItem[],
  /// Set when not every touched file was checked for open comments.
  caption?: string,
};

export type ReadingItem = {
  kb: string,
  artifact_id: string,
  title?: string,
  source_relative?: string,
  opened_at: number,
  read_pct?: number,
  last_section?: string,
};

export type ReadingsLane = {
  available: boolean,
  reason?: string,
  items: ReadingItem[],
  total: number,
};

export type RecallItem = {
  kb: string,
  id: string,
  title?: string,
  source_relative?: string,
  turn_id?: string,
  recalled_at?: number,
  used: boolean,
  pos?: number,
};

export type MemoryLane = {
  available: boolean,
  reason?: string,
  produced: string[],
  produced_total: number,
  recalled: RecallItem[],
};

export type LiveLane = {
  available: boolean,
  reason?: string,
  state?: LiveState,
  holder?: Holder,
  confidence?: Confidence,
  since_secs?: number,
  blocked?: boolean,
  /** Present only while the agent no longer saves the session to its own file. */
  save?: SaveNote,
};

export type SlatePost = {
  seq: number,
  id: string,
  at: number,
  kind: string,
  line: string,
  topic?: string,
};

export type SlateLane = {
  available: boolean,
  reason?: string,
  slug?: string,
  head_seq?: number,
  posts: SlatePost[],
  total: number,
};

export type ChildRow = {
  session_id: string,
  display_name: string,
  started_at: number,
  ended_at: number,
  harness: string,
  substance?: string,
  files_edited_count: number,
  tool_calls: number,
  /** Older daemons omit it; read as 0. */
  error_count?: number,
  parent_session_id?: string,
};

export type ChildrenLane = {
  available: boolean,
  reason?: string,
  total: number,
  items: ChildRow[],
  next_after?: string,
};

// T13 — registry-derived lane (was A3's constant `{available, reason}`):
// `admitted` is always present; `reason`/`term_id`/`harness`/`state`/
// `blocked`/`via` serialize only when set.
export type TerminalLane = {
  available: boolean,
  reason?: string,
  term_id?: string,
  harness?: string,
  state?: LiveState,
  blocked?: boolean,
  admitted: boolean,
  via?: string,
};

/// DISP14 — the card's `control` lane (`kb_core::sessions::card::ControlLane`).
export type ControlLane = {
  available: boolean,
  reason?: string,
  pending_in: number,
  pending_out: number,
  queued_in: number,
  sent: number,
  received: number,
  hands_off: boolean,
};

export type ChildrenResponse = {
  session_id: string,
  total: number,
  items: ChildRow[],
  next_after: string | null,
};

/// A4 — the full `kb-session-card/1` for one session. Unlike the
/// `jsonOrEmpty` fetchers above, failures THROW with the server's reason
/// (problem+json `title: detail`, else `<status> <statusText>`): the
/// session page has no honest empty fallback, so the hook surfaces the
/// error and the page renders a `StateCard` instead of a blank page.
export async function fetchSessionCard(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionCard> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/card`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok) {
    let reason = `${r.status} ${r.statusText}`;
    try {
      const p = (await r.json()) as { title?: string; detail?: string };
      if (p.title) reason = `${p.title}: ${p.detail ?? ""}`;
    } catch {
      // Unparseable body — the status line above is the reason.
    }
    throw new Error(reason);
  }
  return (await r.json()) as SessionCard;
}

/// Handoff — the deterministic brief that starts a NEW session of the target
/// harness from this one (`…/handoff?to=&budget=&tail=`). `to` defaults
/// server-side to the other harness. Failures THROW with the server's reason
/// (problem+json `title: detail`, else `<status> <statusText>`), mirroring
/// `fetchSessionCard`: a 404 (no capture) must surface, not render an empty
/// brief.
export async function fetchSessionHandoff(
  sessionId: string,
  opts: { to?: "claude" | "omp"; budget?: number; tail?: number } = {},
  signal?: AbortSignal,
): Promise<HandoffOut> {
  const params = new URLSearchParams();
  if (opts.to) params.set("to", opts.to);
  if (opts.budget !== undefined) params.set("budget", String(opts.budget));
  if (opts.tail !== undefined) params.set("tail", String(opts.tail));
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/handoff${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok) {
    let reason = `${r.status} ${r.statusText}`;
    try {
      const p = (await r.json()) as { title?: string; detail?: string };
      if (p.title) reason = `${p.title}: ${p.detail ?? ""}`;
    } catch {
      // Unparseable body — the status line above is the reason.
    }
    throw new Error(reason);
  }
  return (await r.json()) as HandoffOut;
}

/// A4 — one page of a session's children (`…/children?after=&limit=`),
/// oldest first by `(started_at, session_id)`. `next_after` is the opaque
/// cursor for the following page (null on the last page). FXA4: failures
/// THROW with the server's reason (problem+json `title: detail`, else
/// `<status> <statusText>`), mirroring `fetchSessionCard` — swallowing a
/// non-2xx into an empty fallback left the page showing the card lane's
/// "N total" header with zero rows and no error caption.
export async function fetchSessionChildren(
  sessionId: string,
  opts: { after?: string; limit?: number } = {},
  signal?: AbortSignal,
): Promise<ChildrenResponse> {
  const params = new URLSearchParams();
  if (opts.after) params.set("after", opts.after);
  if (opts.limit !== undefined) params.set("limit", String(opts.limit));
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/children${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok) {
    let reason = `${r.status} ${r.statusText}`;
    try {
      const p = (await r.json()) as { title?: string; detail?: string };
      if (p.title) reason = `${p.title}: ${p.detail ?? ""}`;
    } catch {
      // Unparseable body — the status line above is the reason.
    }
    throw new Error(reason);
  }
  return (await r.json()) as ChildrenResponse;
}

// W3.A/P4 — the projects facet: one card per registry entry / auto-project.
export async function fetchSessionProjects(
  signal?: AbortSignal,
): Promise<ProjectOut[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/projects`, {
    headers: { Accept: "application/json" },
    signal,
  });
  const body = await jsonOrEmpty<SessionsProjectsResponse>(r, { projects: [] });
  return body.projects;
}

// W3.E/S3 — the by-artifact join: which session (if any) is BEHIND this
// capture artifact, and whether it's the newest capture. Replaces the old
// filename-regex `SessionSelfLink` sid recovery.
export async function fetchSessionByArtifact(
  kb: string,
  artifactId: string,
  signal?: AbortSignal,
): Promise<ByArtifactResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/by-artifact/${encodeURIComponent(kb)}/${encodeURIComponent(artifactId)}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<ByArtifactResponse>(r, { session: undefined, newest: false });
}

// W3.E/S5 — the outline projection of `/view` (`?fields=outline`): `?turn=N`
// deep links resolve the ordinal to the stable `t-<uuid12>` render id via
// this list (`OutlineRow.n` ↔ `.id`), fetched lazily only when a numeric
// `?turn=` is actually present (see `ArtifactPane`'s `useSessionOutline`).
// PF-R1: `turns=all` explicit — `outline` itself isn't windowed by the
// server's new tail-window default (every row covers every turn either
// way), but a `?turn=N` deep link can target ANY ordinal in the session,
// so this fetch states outright that it wants the complete picture rather
// than leaning on outline's current windowing-immunity as an implicit
// guarantee.
export async function fetchSessionOutline(
  sessionId: string,
  signal?: AbortSignal,
): Promise<OutlineRow[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?fields=outline&turns=all`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<Partial<SessionViewResponse>>(r, {});
  return body.outline ?? [];
}

// CONVRAIL — the conversation projection of `/view` (`?fields=conversation`):
// one row per human turn. A derived, capture-scoped read (never live). The
// server is stateless: `gen` is the `capture_gen` the caller already holds and
// a matching answer comes back `unchanged:true` with no rows. A 404 (a session
// with no capture yet) is NOT an error: it resolves to `{ kind: "none" }`.
export type ConversationResult =
  | { kind: "ok"; kb: string; conversation: Conversation }
  | { kind: "none" };

export async function fetchConversation(
  sessionId: string,
  opts: { gen?: string; signal?: AbortSignal } = {},
): Promise<ConversationResult> {
  const params = new URLSearchParams({ fields: "conversation", conv_limit: "100" });
  if (opts.gen) params.set("conv_gen", opts.gen);
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?${params.toString()}`,
    { headers: { Accept: "application/json" }, signal: opts.signal },
  );
  if (r.status === 404) return { kind: "none" };
  if (!r.ok) throw new Error(`conversation fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  if (!body.conversation) return { kind: "none" };
  return { kind: "ok", kb: body.kb ?? "", conversation: body.conversation };
}

// CONVPAGE — one explicit window of the same projection: rows with `n >= from`,
// at most `limit` of them (the server clamps 1..200). No `conv_gen`: a page
// request always wants rows. The answer's `next_cursor` is the first row after
// the window (forward paging); a 404 resolves to `{ kind: "none" }`.
export async function fetchConversationPage(
  sessionId: string,
  opts: { from: number; limit: number; signal?: AbortSignal },
): Promise<ConversationResult> {
  const params = new URLSearchParams({
    fields: "conversation",
    conv_from: String(opts.from),
    conv_limit: String(opts.limit),
  });
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?${params.toString()}`,
    { headers: { Accept: "application/json" }, signal: opts.signal },
  );
  if (r.status === 404) return { kind: "none" };
  if (!r.ok) throw new Error(`conversation page fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  if (!body.conversation) return { kind: "none" };
  return { kind: "ok", kb: body.kb ?? "", conversation: body.conversation };
}

// CONVCOPY — the full turns of one ordinal span (`?fields=turns&turns=A..B`),
// fetched on demand for the rail's "Copy answer". The server windows `turns` by
// ordinal, inclusive; a malformed spec silently degrades to the 50-turn tail, so
// the caller verifies the returned ordinals (`coversRange`). A 404 (no capture)
// resolves to `{ kind: "none" }`; any other non-OK status throws.
export const TURN_SPAN_OPEN_END = 4_294_967_295;

export type TurnSpanResult = { kind: "ok"; turns: Turn[] } | { kind: "none" };

export async function fetchTurnSpan(
  sessionId: string,
  opts: { from: number; to?: number | null; signal?: AbortSignal },
): Promise<TurnSpanResult> {
  const to = opts.to ?? TURN_SPAN_OPEN_END;
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?fields=turns&turns=${opts.from}..${to}`,
    { headers: { Accept: "application/json" }, signal: opts.signal },
  );
  if (r.status === 404) return { kind: "none" };
  if (!r.ok) throw new Error(`turn span fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return { kind: "ok", turns: body.turns ?? [] };
}

// CONVCOPY — where does the row anchored at ordinal `n` end? Two rows from `n`
// (`conv_from=n&conv_limit=2`): rows[0] is this row (its id is returned so the
// caller can detect a changed session) and rows[1], when present, is the next
// anchor. `nextN: null` = the last row (open-ended span).
export type ConvRowEnd = { kind: "ok"; firstId: string | null; nextN: number | null } | { kind: "none" };

export async function fetchConvRowEnd(sessionId: string, n: number, signal?: AbortSignal): Promise<ConvRowEnd> {
  const r = await fetchConversationPage(sessionId, { from: n, limit: 2, signal });
  if (r.kind === "none") return { kind: "none" };
  const rows = r.conversation.rows;
  return { kind: "ok", firstId: rows[0]?.id ?? null, nextN: rows[1]?.n ?? null };
}

// CONV3 — whole-session find over the SAME projection: the server matches the
// full scrubbed prompt, final answer and ask text of EVERY turn and returns the
// matching turn ids with bounded excerpts in an additive `find` block. One row
// is requested (`conv_limit=1`) and the rows are ignored: the answer is never
// merged into paging or the conversation cache. No `conv_gen` (a find always
// answers). `promptOnly` asks for prompt text only (`conv_q_in=prompt`), `newest`
// for the newest matches when there are more than the server lists (`conv_q_end=newest`).
export type ConvFindResult = { kind: "ok"; find: ConvFind } | { kind: "none" };

export async function fetchConversationFind(
  sessionId: string,
  opts: { q: string; promptOnly?: boolean; newest?: boolean; signal?: AbortSignal },
): Promise<ConvFindResult> {
  const params = new URLSearchParams({ fields: "conversation", conv_limit: "1", conv_q: opts.q });
  if (opts.promptOnly) params.set("conv_q_in", "prompt");
  if (opts.newest) params.set("conv_q_end", "newest");
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?${params.toString()}`,
    { headers: { Accept: "application/json" }, signal: opts.signal },
  );
  if (r.status === 404) return { kind: "none" };
  if (!r.ok) throw new Error(`conversation find failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  const find = body.conversation?.find;
  if (!find) throw new Error("conversation find: no find block in the answer");
  return { kind: "ok", find };
}

// W3.C/P5 — lane B of the two-lane sessions search: semantic "has this been
// done?" over the R1 digests, scoped to the current project when given.
export async function fetchSessionRecollect(
  q: string,
  opts: { project?: string; limit?: number } = {},
  signal?: AbortSignal,
): Promise<RecollectResponse> {
  const params = new URLSearchParams({ q });
  if (opts.project) params.set("project", opts.project);
  if (opts.limit !== undefined) params.set("limit", String(opts.limit));
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/recollect?${params.toString()}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<RecollectResponse>(r, { sessions: [], ms: 0 });
}

// P8 — materialise a thread into an editable kb-list/1 list.
// CT-E5 — `narrative` asks the daemon to expand each session into its story
// (capture → files touched → memories produced → memories recalled) instead
// of one entry per transcript, and to write the ordering contract + session
// ids/dates (+ the kb-code session-diff link, when the kb has a `code_url`)
// into the list description. Omitted/false = the unchanged flat shape.
export async function saveThreadAsList(
  kb: string,
  title: string,
  artifactIds: string[],
  narrative = false,
): Promise<SaveThreadResponse | null> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/threads/save`, {
    method: "POST",
    headers: { "Content-Type": "application/json", Accept: "application/json" },
    body: JSON.stringify({ kb, title, artifact_ids: artifactIds, narrative }),
  });
  if (!r.ok) {
    console.warn(`[sessions] save thread: ${r.status}`);
    return null;
  }
  return (await r.json()) as SaveThreadResponse;
}

// P7 — narrative threads: sessions clustered into continued efforts.
export async function fetchSessionThreads(
  signal?: AbortSignal,
): Promise<ThreadOut[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/threads`, {
    headers: { Accept: "application/json" },
    signal,
  });
  const body = await jsonOrEmpty<ThreadsResponse>(r, { threads: [] });
  return body.threads;
}

// A1 — the folder facet: distinct working directories with counts.
export async function fetchSessionFolders(
  signal?: AbortSignal,
): Promise<FolderOut[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/folders`, {
    headers: { Accept: "application/json" },
    signal,
  });
  const body = await jsonOrEmpty<SessionFoldersResponse>(r, { folders: [] });
  return body.folders;
}

const EMPTY_FUNNEL: FunnelResponse = { stages: [] };

// A-w2/R9 — the activity funnel (searched → opened → edited → committed →
// commented), overall or scoped to one project folder. Deterministic +
// LLM-free (#10); federated cross-corpus sum (#28).
export async function fetchSessionFunnel(
  folder?: string,
  signal?: AbortSignal,
  project?: string,
): Promise<FunnelResponse> {
  const params = new URLSearchParams();
  if (folder) params.set("folder", folder);
  if (project) params.set("project", project);
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/funnel${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<FunnelResponse>(r, EMPTY_FUNNEL);
}

// A-w2/R9 — the top research queries per project folder ("what has this
// project been researching"), merged cross-corpus. `folder` accepts the
// full cwd or its basename, matching the sessions-list folder facet; `limit`
// mirrors the server's per-folder top-N (default 5, capped at 50) — a caller
// only after a rollup-wide count (not the top-N display itself) should pass
// the max so it's a closer approximation of "distinct topics", not just the
// top 5 per folder.
export async function fetchResearchRollup(
  folder?: string,
  limit?: number,
  signal?: AbortSignal,
  project?: string,
): Promise<ResearchRollupFolderOut[]> {
  const params = new URLSearchParams();
  if (folder) params.set("folder", folder);
  if (limit !== undefined) params.set("limit", String(limit));
  if (project) params.set("project", project);
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/research-rollup${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<ResearchRollupResponse>(r, { folders: [] });
  return body.folders;
}

const EMPTY_LEDGER: LedgerResponse = {
  days: 0,
  days_out: [],
  totals: { sessions: 0, commits: 0, decisions: 0, active_secs: 0 },
};

/// W6 (moonshots M4) — a project's sessions/commits/decisions/research
/// grouped by UTC day over a trailing window. `project` absent = every
/// project in the window (same "compose, don't require" posture as
/// `fetchSessionFunnel`/`fetchResearchRollup`).
export async function fetchSessionLedger(
  project?: string,
  days?: number,
  signal?: AbortSignal,
): Promise<LedgerResponse> {
  const params = new URLSearchParams();
  if (project) params.set("project", project);
  if (days !== undefined) params.set("days", String(days));
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/ledger${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<LedgerResponse>(r, EMPTY_LEDGER);
}

import type { WorkResponse } from "./generated/WorkResponse";
import type { WorkGroupOut } from "./generated/WorkGroupOut";
import type { WorkMemberOut } from "./generated/WorkMemberOut";
import type { WorkCountsOut } from "./generated/WorkCountsOut";
import type { WorkSkippedOut } from "./generated/WorkSkippedOut";
export type { WorkResponse, WorkGroupOut, WorkMemberOut, WorkCountsOut, WorkSkippedOut };

const EMPTY_WORK: WorkResponse = {
  schema: "kb-session-work/1",
  since: 0,
  scan_capped: false,
  truncated: false,
  groups: [],
  skipped: [],
};

/// A6 — sessions grouped into pieces of work by the fixed named ladder
/// (kb-session-work/1). `project` absent = every project in the window.
export async function fetchSessionWork(
  project?: string,
  signal?: AbortSignal,
): Promise<WorkResponse> {
  const params = new URLSearchParams();
  if (project) params.set("project", project);
  const qs = params.toString();
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/work${qs ? `?${qs}` : ""}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<WorkResponse>(r, EMPTY_WORK);
}

// A4/A6 — the per-session file-activity manifest (read/edit/write, in-corpus
// links + out-of-corpus plain paths).
export async function fetchSessionFiles(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionFileOut[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/files`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionFilesResponse>(r, { files: [] });
  return body.files;
}

// S9 — the per-session decisions log (steering moments).
export async function fetchSessionDecisions(
  sessionId: string,
  signal?: AbortSignal,
): Promise<DecisionOut[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/decisions`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionDecisionsResponse>(r, { decisions: [] });
  return body.decisions;
}

// P5 — the git actions a session produced.
export async function fetchSessionCommits(
  sessionId: string,
  signal?: AbortSignal,
): Promise<CommitOut[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/commits`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionCommitsResponse>(r, { commits: [] });
  return body.commits;
}

// MI-W4.6 — the provenance thread's 3rd hop: which files `sha` (one of
// `sessionId`'s commits) touched, and whether each has changed again since.
// On-demand (only fetched once a commit row is expanded) — never part of
// `useSessionDetail`'s composite fetch.
const COMMIT_FILES_UNAVAILABLE: CommitFilesResponse = {
  available: false,
  files: [],
  truncated: false,
};

export async function fetchCommitFiles(
  sessionId: string,
  sha: string,
  signal?: AbortSignal,
): Promise<CommitFilesResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/commits/${encodeURIComponent(sha)}/files`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<CommitFilesResponse>(r, COMMIT_FILES_UNAVAILABLE);
}

// A7 — the reverse link: which sessions touched this artifact.
export async function fetchArtifactSessions(
  kb: string,
  artifactId: string,
  signal?: AbortSignal,
): Promise<ArtifactSessionsResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/artifacts/${encodeURIComponent(kb)}/${encodeURIComponent(artifactId)}/sessions`,
    { headers: { Accept: "application/json" }, signal },
  );
  // A failure must not read as "no session wrote this".
  if (!r.ok && r.status !== 404) throw new Error(`${r.status} ${r.statusText}`);
  return jsonOrEmpty<ArtifactSessionsResponse>(r, { sessions: [] });
}

export async function fetchSession(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionDetail | null> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (r.status === 404) return null;
  if (!r.ok) {
    console.warn(`[sessions] detail ${sessionId}: ${r.status}`);
    return null;
  }
  return (await r.json()) as SessionDetail;
}

/** A non-404 failure of `GET /api/sessions/{id}` (a server error, not "unknown"). */
export class SessionFetchError extends Error {
  readonly status: number;
  constructor(status: number) {
    super(`session detail: ${status}`);
    this.name = "SessionFetchError";
    this.status = status;
  }
}

/**
 * Like `fetchSession`, but only a 404 is `null` ("unknown session"): any other
 * non-ok answer throws `SessionFetchError` so a caller can tell "does not exist"
 * from "could not load" (the launcher's prefill must not call a 500 unknown).
 * `fetchSession` is shared and keeps its lenient null.
 */
export async function fetchSessionStrict(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionDetail | null> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (r.status === 404) return null;
  if (!r.ok) throw new SessionFetchError(r.status);
  return (await r.json()) as SessionDetail;
}

const EMPTY_WHY: WhyResponse = { path: "", basename: "", sessions: [] };

// R2 — why is this file the way it is: the touching sessions + their reasoning.
export async function fetchWhy(
  path: string,
  signal?: AbortSignal,
): Promise<WhyResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/why?path=${encodeURIComponent(path)}`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<WhyResponse>(r, EMPTY_WHY);
}

// R4 — the research / tool-usage signals a session produced.
export async function fetchSessionResearch(
  sessionId: string,
  signal?: AbortSignal,
): Promise<ResearchOut[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/research`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionResearchResponse>(r, { research: [] });
  return body.research;
}

const EMPTY_COMMENTS: SessionCommentsResponse = {
  artifacts: [],
  total: 0,
  raised: [],
};

// R5/R8 — open comments on touched artifacts + comments raised in the window.
export async function fetchSessionComments(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionCommentsResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/comments`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<SessionCommentsResponse>(r, EMPTY_COMMENTS);
}

export async function fetchSessionMemories(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionMemoryHit[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/memories`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionMemoriesResponse>(r, {
    memories: [],
  });
  return body.memories;
}

const EMPTY_RECALLS: SessionRecallsResponse = { recalls: [] };

/// MI-W4.2c — the PULL side of `fetchSessionMemories`' WRITE side: every
/// memory this session's `kb-recall` hook actually injected.
export async function fetchSessionRecalls(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionRecallHit[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/recalls`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionRecallsResponse>(r, EMPTY_RECALLS);
  return body.recalls;
}

export async function fetchSessionTouches(
  sessionId: string,
  signal?: AbortSignal,
): Promise<TouchesResponse> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/touches`,
    { headers: { Accept: "application/json" }, signal },
  );
  return jsonOrEmpty<TouchesResponse>(r, {
    artifact_ids: [],
    confidence: "exact",
    artifacts: [],
  });
}

import type { SessionReadingRow } from "./generated/SessionReadingRow";
import type { SessionReadingsResponse } from "./generated/SessionReadingsResponse";
export type { SessionReadingRow, SessionReadingsResponse };

/// RP-track — what the human READ in the SPA during the session window (the
/// read-counterpart to /touches, which is what the agent referenced in the
/// transcript). Best-effort: 404 / bad JSON → [].
export async function fetchSessionReadings(
  sessionId: string,
  signal?: AbortSignal,
): Promise<SessionReadingRow[]> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/readings`,
    { headers: { Accept: "application/json" }, signal },
  );
  const body = await jsonOrEmpty<SessionReadingsResponse>(r, { readings: [] });
  return body.readings;
}

// W7 (sessions-rethink R15/LF-1/LF-3b) — live-follow. Both routes are
// loopback-only HARD server-side (LF-5) — a non-loopback daemon simply
// answers `{enabled:false}`/403, which the callers below treat as "Tier-1
// unavailable here" rather than an error (never surfaced as a hard UI
// failure, same posture as every other best-effort fetcher in this file).

import type { PresenceResponse } from "./generated/PresenceResponse";
import type { LiveDeltaResponse } from "./generated/LiveDeltaResponse";
export type { PresenceResponse, LiveDeltaResponse };
export type { PresenceEntry } from "./generated/PresenceEntry";

const EMPTY_PRESENCE: PresenceResponse = { enabled: false, live: [] };

/// LF-1 — the stat-only Tier-1 presence probe. Polled 30s, visibility-gated,
/// from `/sessions` and an open session page ONLY (`useSessionPresence`,
/// the #23 exception ledger's `ambient` precedent). A non-loopback/
/// unconfigured daemon degrades to `{enabled:false, live:[]}` — never
/// thrown, never logged as a warning (this is the EXPECTED shape for prod).
export async function fetchSessionPresence(
  signal?: AbortSignal,
): Promise<PresenceResponse> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/presence`, {
    headers: { Accept: "application/json" },
    signal,
  });
  return jsonOrEmpty<PresenceResponse>(r, EMPTY_PRESENCE);
}

// LSC-4 — the live-sessions cockpit read. Distinct from the LF-1/Tier-1
// `presence`/`live` pair above: `live-status` is `auth_bearer` (NOT
// loopback-only — design §6's documented graduation for METADATA, never raw
// transcript bytes), fans out over `state.kbs` server-side (invariant #28),
// and merges LSC-2's in-memory beat registry with a Tier-0 capture-derived
// fallback so a freshly-restarted daemon is honest rather than empty. A
// daemon miss/error degrades to an empty list — same best-effort posture as
// every other list fetcher in this file, never a hard UI failure.

import type { LiveStatusResponse } from "./generated/LiveStatusResponse";
import type { LiveStatusRow } from "./generated/LiveStatusRow";
export type { LiveStatusResponse, LiveStatusRow };

const EMPTY_LIVE_STATUS: LiveStatusResponse = { sessions: [] };

export async function fetchLiveStatus(
  signal?: AbortSignal,
): Promise<LiveStatusRow[]> {
  const r = await fetch(`${currentDaemonBase()}/api/sessions/live-status`, {
    headers: { Accept: "application/json" },
    signal,
  });
  const body = await jsonOrEmpty<LiveStatusResponse>(r, EMPTY_LIVE_STATUS);
  return body.sessions;
}

/// LF-3b — one delta poll against the live-tail route. `raw=true` requests
/// decoded JSONL lines instead of interpreted `session-view/1` events.
/// Callers loop (`from = next_from`) until `next_from === size`. Throws on
/// a non-2xx/network failure — unlike the other best-effort fetchers in
/// this file, `useLiveTail` (the sole caller) needs to distinguish
/// "nothing new" from "the daemon can't serve this at all" so it can stop
/// polling + surface an honest state rather than retry forever.
export async function fetchLiveDelta(
  sessionId: string,
  from: number,
  raw: boolean,
  signal?: AbortSignal,
): Promise<LiveDeltaResponse> {
  const params = new URLSearchParams({ from: String(from) });
  if (raw) params.set("raw", "1");
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/live?${params.toString()}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok) {
    throw new Error(`live delta fetch failed: ${r.status}`);
  }
  return (await r.json()) as LiveDeltaResponse;
}

// ---- CVDATA: Conversation-view turn windows (appended region) ----

export interface SessionTurns {
  turns: Turn[];
  turnsTotal: number;
  turnsReturned: number;
}
export interface TurnsWithGen {
  turns: Turn[];
  turnsTotal: number;
  captureGen: string;
}
export interface GenProbe {
  unchanged: boolean;
  captureGen: string;
}

function viewUrl(sessionId: string, params: URLSearchParams): string {
  return `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sessionId)}/view?${params.toString()}`;
}

/** `turns` spec: a tail count (`"40"`), an inclusive ordinal range (`"12..51"`) or `"all"`. */
export async function fetchSessionTurns(
  sessionId: string,
  spec: string,
  signal?: AbortSignal,
): Promise<SessionTurns> {
  // TURNSLIM: always the lean shape. With `turns=all` (Find over tool output) the daemon keeps every
  // result body whole, so nothing Find reads is missing. A daemon that predates the token ignores it.
  const params = new URLSearchParams({ fields: "turns,lean", turns: spec });
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return { turns: [], turnsTotal: 0, turnsReturned: 0 };
  if (!r.ok) throw new Error(`session turns fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return {
    turns: body.turns ?? [],
    turnsTotal: body.turns_total ?? 0,
    turnsReturned: body.turns_returned ?? (body.turns ?? []).length,
  };
}

/**
 * The tail window together with the response's OWN `capture_gen`, so the turns
 * and the generation that describes them arrive atomically. `null` on a 404.
 */
export async function fetchTurnsWithGen(
  sessionId: string,
  n: number | string,
  signal?: AbortSignal,
): Promise<TurnsWithGen | null> {
  // TURNSLIM: always lean, as in `fetchSessionTurns`.
  const params = new URLSearchParams({
    fields: "turns,conversation,lean",
    conv_limit: "1",
    turns: String(n),
  });
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(`session turns fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return {
    turns: body.turns ?? [],
    turnsTotal: body.turns_total ?? 0,
    captureGen: body.conversation?.capture_gen ?? "",
  };
}

/**
 * TURNSLIM: ONE turn in the FULL shape (no `lean` token), for the on-demand read behind a
 * truncated tool result's "show full result". `null` on a 404 or when the turn is not there.
 */
export async function fetchFullTurn(sessionId: string, ordinal: number, signal?: AbortSignal): Promise<Turn | null> {
  const params = new URLSearchParams({ fields: "turns", turns: `${ordinal}..${ordinal}` });
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return null;
  if (!r.ok) throw new Error(`session turn fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return (body.turns ?? []).find((t) => t.ordinal === ordinal) ?? null;
}

/** Cheap freshness probe: no turns, no rows when `heldGen` is still current. */
export async function probeConversationGen(
  sessionId: string,
  heldGen: string,
  signal?: AbortSignal,
): Promise<GenProbe> {
  const params = new URLSearchParams({ fields: "conversation", conv_limit: "1", conv_gen: heldGen });
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return { unchanged: false, captureGen: "" };
  if (!r.ok) throw new Error(`conversation probe failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return {
    unchanged: body.conversation?.unchanged === true,
    captureGen: body.conversation?.capture_gen ?? "",
  };
}

// ---- SUBAG: the Conversation view's subagent strip (appended region) ----

import type { SubagentSummary } from "./generated/SubagentSummary";
import type { WorkflowAgents } from "./generated/WorkflowAgents";
export type { SubagentSummary, WorkflowAgents };

export interface SessionSubagents {
  /** The corpus and artifact id of the capture the rows describe ("" when the daemon named none). */
  kb: string;
  artifactId: string;
  /** One row per subagent transcript captured as a sidecar of this session. */
  subagents: SubagentSummary[];
  /** What the session's workflows started; absent without workflow agents. */
  workflows?: WorkflowAgents;
}

/** `fields=subagents` of `/view`: no turns are serialized. A 404 (no capture yet) is empty, not an error. */
export async function fetchSessionSubagents(sessionId: string, signal?: AbortSignal): Promise<SessionSubagents> {
  const params = new URLSearchParams({ fields: "subagents" });
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return { kb: "", artifactId: "", subagents: [] };
  if (!r.ok) throw new Error(`session subagents fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  return {
    kb: body.kb ?? "",
    artifactId: body.artifact_id ?? "",
    subagents: body.subagents ?? [],
    ...(body.workflow_agents ? { workflows: body.workflow_agents } : {}),
  };
}

// ---- SUBAGTURNS: one subagent's own turns (appended region) ----

import type { SubagentViewInfo } from "./generated/SubagentViewInfo";

export interface SubagentTurns extends SessionTurns {
  /** False on a 404: the session has no capture, or none of its subagent rows is named `agent`. */
  found: boolean;
  /** What an `agent` read says about the sidecar; null for a session's own transcript. */
  subagent: SubagentViewInfo | null;
}

/**
 * The turns of one subagent, in the windows `fetchSessionTurns` reads (`spec` is its `turns`
 * grammar). With `agent` they are the turns of that sidecar of `sessionId` (the `agent_id` of a
 * `fields=subagents` row); without it they are `sessionId`'s own turns, for a subagent that was
 * captured as a session of its own. Lean unless `full` asks for whole bodies (one turn at a time).
 * A 404 is `found: false`, not an error; any other failure throws. So does an `agent` answer with
 * no `subagent` member: a daemon that predates `agent` ignores it and serves the session's own
 * turns, which must never be shown as the subagent's.
 */
export async function fetchSubagentTurns(
  sessionId: string,
  opts: { agent?: string | null; spec: string; full?: boolean },
  signal?: AbortSignal,
): Promise<SubagentTurns> {
  const params = new URLSearchParams({ fields: opts.full ? "turns" : "turns,lean", turns: opts.spec });
  if (opts.agent) params.set("agent", opts.agent);
  const r = await fetch(viewUrl(sessionId, params), { headers: { Accept: "application/json" }, signal });
  if (r.status === 404) return { turns: [], turnsTotal: 0, turnsReturned: 0, found: false, subagent: null };
  if (!r.ok) throw new Error(`subagent turns fetch failed: ${r.status}`);
  const body = (await r.json()) as Partial<SessionViewResponse>;
  if (opts.agent && !body.subagent) throw new Error("subagent turns fetch failed: the daemon ignored `agent`");
  const turns = body.turns ?? [];
  return {
    turns,
    turnsTotal: body.turns_total ?? 0,
    turnsReturned: body.turns_returned ?? turns.length,
    found: true,
    subagent: body.subagent ?? null,
  };
}
