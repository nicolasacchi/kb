// RAILNOW — the pure model of the Now tab. No React, no clock (the caller
// passes `nowUnix`), no fetching: every section is derived from data the
// terminal already holds (live-status row, session card, conversation
// projection, the project's board, terminal list and attention marks) and says how
// fresh it is. Nothing here reads terminal bytes, scores or ranks anything.

import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { Conversation } from "../../../api/generated/Conversation";
import type { SessionCard } from "../../../api/sessions";
import type { SlateBoardCard } from "../../../api/slateTypes";
import type { TermRow } from "../../../api/terms";
import { humanizeDuration, relativeAge } from "../../../lib/time";
import { launchHarnessLabel } from "../../../lib/termLaunch";
import { describeLive } from "../../hub/activity";
import { RUN_LABEL, runOfLive, type RunState } from "../../hub/runState";
import { joinHub, termHarness, type HubRow } from "../../hub/termHub";
import { rowAsks } from "../../needs/askFacts";
import { deriveNeeds, type NeedsSource, type NeedsYou } from "../../needs/needsYou";
import type { TermMarks } from "../../notify/attention";
import { takeLine, takeOf } from "./boardLine";
import { contextPercent, contextWindowAssumed } from "./contextWindow";

export const NOW_SECTION_ORDER = ["needs", "activity", "answer", "siblings", "notes", "stats", "queue"] as const;
export type NowSectionId = (typeof NOW_SECTION_ORDER)[number];

export const LIVE_FRESH = "live, polled 10 s";
export const CAPTURE_FRESH = "as of last capture";
export const TERMS_FRESH = "live, updates on change";
const ANSWER_CLAMP = 600;
const SIBLING_CAP = 8;

export type NeedsKind = "permission" | "question" | "plan" | "waiting";

export interface NeedsView {
  kind: NeedsKind;
  /** The tool a permission prompt names. */
  tool: string | null;
  /** "just now" / "4m ago" since the block began, or null when unknown. */
  since: string | null;
  /** The question text, else the pending request, else the live detail reason, else "Waiting for you". */
  text: string;
  textSource: "question" | "request" | "reason" | "default";
  /** Muted secondary line; never the question. */
  lastLine: string | null;
  /** kb cannot tell whether it still stands. */
  unsure?: true;
  /** Questions that wait behind this one. */
  more?: number;
}

export interface ActivityView {
  lastTool: { name: string; since: string | null } | null;
  background: { agent: number; shell: number; other: number } | null;
  /** How many agents the last save has; 0 where it says nothing. Never summed into any stat. */
  savedAgents: number;
}

/** A session beside this one, in two lines that are always there: a take that comes or goes moves nothing. */
export interface SiblingView {
  /** The terminal, or null for a session that runs outside kb: its row goes to the session's page. */
  id: string | null;
  /** Its verified session. */
  sid: string | null;
  title: string;
  /** The project a click goes to, for "N more". */
  project: string;
  state: string;
  tone: "wait" | "run" | "idle";
  line: string;
  /** The whole of what `line` cuts. */
  tip: string;
  lineTone: "wait" | "calm";
  mark: "asks" | "finished" | null;
}

export interface SiblingsView {
  rows: SiblingView[];
  /** How many more there are, and the project they are of. */
  more: number;
  project: string | null;
}

export interface StatRow {
  id: "tokens" | "cache" | "turns" | "tools" | "time" | "turn" | "wait" | "context" | "cost";
  label: string;
  value: string;
  /** Where the figure came from, when it matters (context, cost). */
  source?: string;
}

export interface StatsView {
  available: boolean;
  reason: string | null;
  rows: StatRow[];
  /** BINDFIX: the session is live-only (no capture yet): the figures appear after the first capture. */
  pending?: true;
}

/** The one wording for a figure that needs a capture the session does not have yet. */
export const AFTER_FIRST_CAPTURE = "Appears after the first capture";

interface Base<K extends NowSectionId> {
  id: K;
  title: string;
  fresh: string;
}
export type NowSection =
  | (Base<"needs"> & { needs: NeedsView })
  | (Base<"activity"> & { activity: ActivityView })
  | (Base<"answer"> & { text: string; pending?: true })
  | (Base<"siblings"> & { siblings: SiblingsView })
  | Base<"notes">
  | (Base<"stats"> & { stats: StatsView })
  | Base<"queue">;

export interface NowModel {
  /** False while the terminal has no bound session: sections 1-7 are not derived. */
  linked: boolean;
  sections: NowSection[];
}

export interface NowInput {
  /** This terminal's id (siblings exclude it). */
  termId: string;
  /** The bound session id, when linked. */
  sid?: string;
  /** The live-status row of the bound session, when the registry has one. */
  row?: LiveStatusRow | null;
  /** The row the "Needs you" section speaks from (none while the session is snoozed); absent = `row`. */
  needsRow?: LiveStatusRow | null;
  card?: SessionCard | null;
  /** The conversation projection; only consulted while the row is blocked. */
  conv?: Conversation | null;
  /** The questions on the project's board that wait for the operator. */
  waits?: readonly SlateBoardCard[];
  /** What is taken on that board, and when it was read (unix seconds). */
  takes?: readonly SlateBoardCard[];
  boardUnix?: number;
  /** Notes for all agents can stand here: the project has a board that is open, or can get one. */
  notes?: boolean;
  terms?: readonly TermRow[];
  /** False when the terminal list could not be read: the siblings section is dropped. */
  termsOk?: boolean;
  live?: readonly LiveStatusRow[];
  marks?: TermMarks;
  /** BINDFIX: `sid` is the server's cwd guess: a guessed "needs you" is never shown. */
  presumed?: boolean;
  nowUnix: number;
}

function ageText(unix: number | null | undefined, nowUnix: number): string | null {
  if (typeof unix !== "number" || !Number.isFinite(unix) || unix <= 0) return null;
  const a = relativeAge(unix, nowUnix * 1000);
  return a === "now" ? "just now" : `${a} ago`;
}

const TEXT_SOURCE: Record<NeedsSource, NeedsView["textSource"]> = {
  capture: "question",
  request: "request",
  beat: "reason",
  none: "default",
};

/** The one derivation (`needsYou.ts`) in this tab's words. A reason with no tool and no request asks for no named permission. */
function needsView(n: NeedsYou, row: LiveStatusRow, nowUnix: number): NeedsView {
  const bare = n.kind === "permission" && n.tool === undefined && row.request === undefined;
  return {
    kind: bare || n.kind === "attention" ? "waiting" : n.kind,
    tool: n.kind === "permission" ? (n.tool ?? null) : null,
    since: ageText(n.sinceUnix, nowUnix),
    text: n.text,
    textSource: TEXT_SOURCE[n.source],
    lastLine: row.last_line && row.last_line.trim() !== "" ? row.last_line : null,
    ...(n.unsure ? { unsure: n.unsure } : {}),
    ...(n.more !== undefined ? { more: n.more } : {}),
  };
}

function deriveActivity(row: LiveStatusRow | null | undefined, card: SessionCard | null | undefined, nowUnix: number): ActivityView {
  const bg = row?.background;
  const lane = card?.children?.available ? card.children : null;
  return {
    lastTool: row?.last_tool ? { name: row.last_tool, since: ageText(row.last_tool_at, nowUnix) } : null,
    background: bg && bg.agent + bg.shell + bg.other > 0 ? { agent: bg.agent, shell: bg.shell, other: bg.other } : null,
    savedAgents: lane?.total ?? 0,
  };
}

const NA = "n/a";

function int(n: number | null | undefined): string {
  if (typeof n !== "number" || !Number.isFinite(n)) return NA;
  return String(Math.round(n)).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
}

function secs(n: number | null | undefined): string {
  if (typeof n !== "number" || !Number.isFinite(n)) return NA;
  return n < 1 ? "0s" : humanizeDuration(n * 1000);
}

function pct(r: number | null | undefined): string {
  return typeof r === "number" && Number.isFinite(r) ? `${Math.round(r * 100)}%` : NA;
}

const SOURCE_CAPTION: Record<string, string> = {
  timestamps: "from record timestamps",
  harness_reported: "harness-reported turn times",
  mixed: "mixed sources",
};

export function deriveStats(card: SessionCard | null | undefined, row: LiveStatusRow | null | undefined): StatsView {
  const lane = card?.stats;
  const rows: StatRow[] = [];
  const s = lane?.available ? lane.stats : undefined;
  if (s) {
    const t = s.time;
    rows.push(
      { id: "tokens", label: "Tokens in / out", value: `${int(s.input_tokens)} / ${int(s.output_tokens)}` },
      { id: "cache", label: "Cache read / write", value: `${int(s.cache_read_tokens)} / ${int(s.cache_write_tokens)} (hit ${pct(s.cache_hit_ratio)})` },
      { id: "turns", label: "Turns", value: int(s.turns) },
      { id: "tools", label: "Tool calls", value: int(s.tool_calls) },
      { id: "time", label: "Active / wall", value: `${secs(t.active_secs)} / ${secs(t.wall_secs)}` },
      {
        id: "turn",
        label: "Per turn mean / median / max",
        value: `${secs(t.turn_mean_secs)} / ${secs(t.turn_median_secs)} / ${secs(t.turn_max_secs)}`,
        source: t.turn_source ? (SOURCE_CAPTION[t.turn_source] ?? t.turn_source) : undefined,
      },
      {
        id: "wait",
        label: "Operator wait",
        value: `${secs(t.wait_secs)} in ${int(t.wait_gaps)} gaps (${int(t.wait_gaps_excluded)} excluded)`,
      },
    );
  }
  // Context: the harness-reported live percentage wins over the computed one.
  const live = row?.status?.context_pct;
  const model = lane?.model ?? row?.status?.model;
  if (typeof live === "number" && Number.isFinite(live)) {
    rows.push({ id: "context", label: "Context", value: `${Math.round(live)}%`, source: "harness-reported, live" });
  } else if (s) {
    const p = contextPercent(s.context_tokens, model);
    const assumed = contextWindowAssumed(model);
    const over = assumed && typeof s.context_tokens === "number" && s.context_tokens > 200_000;
    if (p !== null && over) {
      // Past the assumed 200k window the model must be a 1M variant: no percentage.
      rows.push({ id: "context", label: "Context", value: `${int(s.context_tokens)} tokens`, source: "window unknown (above 200k; likely a 1M variant)" });
    } else if (p !== null) {
      rows.push({
        id: "context",
        label: "Context",
        value: `${assumed ? "~" : ""}${p}% (${int(s.context_tokens)} tokens)`,
        source: assumed ? "approximate: assumes a 200k window, computed from the last capture" : "computed from the last capture",
      });
    } else {
      rows.push({
        id: "context",
        label: "Context",
        value: s.context_tokens == null ? NA : `${int(s.context_tokens)} tokens`,
        source: s.context_tokens == null ? undefined : "window unknown for this model",
      });
    }
  }
  // Cost only when the harness reported one; never estimated.
  const liveCost = row?.status?.cost_usd;
  if (typeof liveCost === "number" && Number.isFinite(liveCost)) {
    rows.push({ id: "cost", label: "Cost", value: `$${liveCost.toFixed(2)}`, source: "harness-reported, live" });
  } else if (s && typeof s.cost_usd === "number" && Number.isFinite(s.cost_usd)) {
    const at = formatReportedAt(s.cost_reported_at);
    rows.push({
      id: "cost",
      label: "Cost",
      value: `$${s.cost_usd.toFixed(2)}`,
      source: at ? `harness-reported, as reported at ${at}` : "harness-reported, last capture",
    });
  }
  return {
    available: rows.length > 0,
    reason: lane && !lane.available ? (lane.reason ?? "unavailable") : card ? null : "loading",
    rows,
    ...(card?.capture_pending && rows.length === 0 ? { pending: true as const } : {}),
  };
}

/** Local absolute time for an ISO timestamp, or null when it does not parse. */
function formatReportedAt(iso: string | null | undefined): string | null {
  if (!iso) return null;
  const t = Date.parse(iso);
  return Number.isFinite(t) ? new Date(t).toLocaleString() : null;
}

function clamp(text: string, max: number): string {
  const t = text.trim();
  return t.length <= max ? t : `${t.slice(0, max).trimEnd()}...`;
}

/** What stands on a row's second line: the first of these that is true. */
function secondLine(sid: string | null, harness: string, i: NowInput): Pick<SiblingView, "line" | "tip" | "lineTone"> {
  const program = launchHarnessLabel(harness);
  if (sid !== null && (i.waits ?? []).some((c) => c.who.session_id === sid)) {
    return { line: "Has a question for you", tip: "Has a question for you", lineTone: "wait" };
  }
  const take = takeOf(i.takes ?? [], sid);
  if (take === undefined) return { line: program, tip: program, lineTone: "calm" };
  const t = takeLine(take, i.boardUnix ?? i.nowUnix, i.nowUnix);
  return { line: t.text, tip: t.tip, lineTone: t.twice ? "wait" : "calm" };
}

const TONE: Readonly<Record<RunState, SiblingView["tone"]>> = { needs: "wait", working: "run", stalled: "run", idle: "idle", starting: "idle", ended: "idle" };

function stateOf(run: RunState, mark: SiblingView["mark"]): Pick<SiblingView, "state" | "tone"> {
  if (run === "needs" || mark === "asks") return { state: "waiting for you", tone: "wait" };
  if (run === "idle" && mark === "finished") return { state: "finished", tone: "run" };
  return { state: RUN_LABEL[run], tone: TONE[run] };
}

function terminalRow(r: HubRow, i: NowInput): SiblingView {
  const m = (i.marks ?? {})[r.term.id];
  const mark = m?.asks ? "asks" : m?.finishedUnseen ? "finished" : null;
  const sid = r.term.session_id ?? null;
  return { id: r.term.id, sid, title: r.title, project: r.project, mark, ...stateOf(r.run, mark), ...secondLine(sid, termHarness(r.term), i) };
}

/**
 * The sessions that took something here and run outside kb now, as far as the daemon knows. The board alone is no
 * proof: it holds a take for hours after the last sign of a session.
 */
function outsideRows(i: NowInput, terms: readonly HubRow[]): SiblingView[] {
  const held = new Set(terms.flatMap((r) => [r.term.session_id, r.term.ended?.resume.resume_sid]));
  return (i.live ?? [])
    .filter((l) => l.place === "outside" && l.state !== "finished" && l.state !== "presumed_ended")
    .filter((l) => l.session_id !== i.sid && !held.has(l.session_id) && takeOf(i.takes ?? [], l.session_id) !== undefined)
    .map((l): SiblingView => ({
      id: null,
      sid: l.session_id,
      title: l.name ?? l.title ?? describeLive(l, runOfLive(l)).headline,
      project: "",
      state: "outside kb",
      tone: "idle",
      mark: null,
      ...secondLine(l.session_id, l.harness, i),
    }));
}

/** In the order of the list of terminals, never by what a session took. */
export function deriveSiblings(i: NowInput): SiblingsView {
  const rows = joinHub(i.terms ?? [], i.live ?? [], { labels: {}, pins: new Set<string>() });
  const self = rows.find((r) => r.term.id === i.termId);
  if (self === undefined) return { rows: [], more: 0, project: null };
  const all = [
    // `tier === "ended"`: a dead pane, a stale row whose holder does not answer, or an `ended` fact (BPH-S3).
    ...rows.filter((r) => r.term.id !== i.termId && r.tier !== "ended" && r.project === self.project).map((r) => terminalRow(r, i)),
    ...outsideRows(i, rows),
  ];
  return { rows: all.slice(0, SIBLING_CAP), more: Math.max(0, all.length - SIBLING_CAP), project: self.project };
}

/** Build the Now tab's sections, in `NOW_SECTION_ORDER`, each with its freshness. */
export function buildNow(i: NowInput): NowModel {
  const linked = !!i.sid;
  const out: NowSection[] = [];
  const row = i.row ?? null;
  if (linked) {
    const asking = i.presumed ? null : i.needsRow === undefined ? row : i.needsRow;
    const needs = deriveNeeds(asking, i.conv ? { kind: "ok", kb: "", conversation: i.conv } : undefined);
    if (needs !== null && asking) {
      out.push({ id: "needs", title: "Needs you", fresh: LIVE_FRESH, needs: needsView(needs, asking, i.nowUnix) });
    }
    const act = deriveActivity(row, i.card, i.nowUnix);
    out.push({ id: "activity", title: "Activity", fresh: LIVE_FRESH, activity: act });
    const o = i.card?.outcome;
    if (o?.available && typeof o.last_assistant_text === "string" && o.last_assistant_text.trim() !== "") {
      out.push({ id: "answer", title: "Latest answer", fresh: CAPTURE_FRESH, text: clamp(o.last_assistant_text, ANSWER_CLAMP) });
    } else if (i.card?.capture_pending) {
      out.push({ id: "answer", title: "Latest answer", fresh: CAPTURE_FRESH, text: AFTER_FIRST_CAPTURE, pending: true });
    }
  }
  if (i.termsOk !== false) {
    const siblings = deriveSiblings(i);
    if (siblings.rows.length > 0) out.push({ id: "siblings", title: "Also on this project", fresh: TERMS_FRESH, siblings });
  }
  if (i.notes) out.push({ id: "notes", title: "Notes for all agents", fresh: "" });
  if (linked) {
    out.push({ id: "stats", title: "Session stats", fresh: CAPTURE_FRESH, stats: deriveStats(i.card, row) });
  }
  out.push({ id: "queue", title: "Prompt queue", fresh: "" });
  out.sort((a, b) => NOW_SECTION_ORDER.indexOf(a.id) - NOW_SECTION_ORDER.indexOf(b.id));
  return { linked, sections: out };
}

/** 1 iff the bound session is blocked on the operator. */
export function nowBadge(row: LiveStatusRow | null | undefined): number | undefined {
  return rowAsks(row) ? 1 : undefined;
}
