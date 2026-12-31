// DISP14 — the Dispatch board's pure derivations. No React, no fetch: the
// ordering, the thread indent, the labels and the Needs-you list are all
// decided here so they can be pinned by plain unit tests.
//
// Everything is SURFACED, never scored: nothing below ranks an act by
// anything but time and thread structure, and no label says "verified".

import type {
  DispatchAct,
  DispatchKind,
  DispatchPolicy,
  DispatchResumeCost,
  RuleDraftBody,
  RuleEffect,
  RuleMatch,
  RuleScopeKind,
  RuleTool,
} from "../api/dispatch";
import type { RequestKind } from "../api/generated/RequestKind";

/** The kinds an act can be delivered as (the rest are the operator's own rows). */
const DELIVERABLE: readonly DispatchKind[] = [
  "start",
  "send",
  "answer",
  "ask",
  "resume",
  "reply",
  "interrupt",
];

/** The thread indent never goes deeper than the ledger's own depth cap. */
export const MAX_INDENT = 3;

export function isDeliverable(a: Pick<DispatchAct, "kind">): boolean {
  return DELIVERABLE.includes(a.kind);
}

/** An act that waits for the operator's tap (a stop waits too: it takes work away only once approved). */
export function isPending(a: Pick<DispatchAct, "kind" | "state">): boolean {
  return (isDeliverable(a) || a.kind === "stop") && a.state === "pending-operator";
}

/** Seconds a pending act has left (negative once past), or null when the daemon sent no window. */
export function secondsLeft(a: Pick<DispatchAct, "expires_at">, nowMs: number): number | null {
  return a.expires_at === undefined ? null : a.expires_at - Math.floor(nowMs / 1000);
}

/** True once a pending act's consent window has closed (the daemon may not have written the row yet). */
export function isExpiredLocally(a: Pick<DispatchAct, "expires_at">, nowMs: number): boolean {
  const left = secondsLeft(a, nowMs);
  return left !== null && left <= 0;
}

/** How many acts wait for a tap AND can still be released (the chip's number). */
export function pendingCount(acts: readonly DispatchAct[], nowMs: number): number {
  return acts.filter((a) => isPending(a) && !isExpiredLocally(a, nowMs)).length;
}

/** `4:07`-style time left; `expired` at or past zero. */
export function leftText(seconds: number): string {
  if (seconds <= 0) return "expired";
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return `${m}:${String(s).padStart(2, "0")}`;
}

/** One line for the consent card of a pending `resume`: segments always, size only when the daemon knows it. */
export function resumeCostText(cost: DispatchResumeCost): string {
  const n = cost.segments;
  const parts = [`${n} ${n === 1 ? "segment" : "segments"}`];
  if (cost.bytes !== undefined) parts.push(`~${(cost.bytes / (1024 * 1024)).toFixed(1)} MiB`);
  return `Resumes a finished session: ${parts.join(", ")}`;
}

/**
 * DISP42: a Claude permission request, or an agent's proposal on one: an `answer` act that carries arguments and no
 * question (an AskUserQuestion answer carries a question and keeps the generic card).
 */
export function isPermission(a: Pick<DispatchAct, "kind" | "answers">): boolean {
  return a.kind === "answer" && !!a.answers && !a.answers.question;
}

/** DISP42: an agent's proposal on a permission request (it names the request in `parent`). */
export function isPermProposal(a: Pick<DispatchAct, "kind" | "answers" | "parent">): boolean {
  return isPermission(a) && a.parent !== null;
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

// ---------------------------------------------------------------------------
// DISP24 - the per-session filter, the chain summary, the stop-chain wording
// and the "controlled" set. All pure; everything is surfaced, never scored.
// ---------------------------------------------------------------------------

/** The board's URL filter: one session, or one chain root. Both are optional. */
export interface BoardFilter {
  session?: string;
  root?: string;
  /** DISP31 `?pending=1`: only the acts waiting for the operator's tap. */
  pending?: boolean;
  /** BOARDCOLS `?view=columns`: the Columns layout. Absent = List (and the href stays byte-identical). */
  view?: "columns";
  /** BOARDCOLS `?act=d-N`: scroll to and highlight one act. Never narrows the list. */
  act?: string;
}

const FILTER_TOKEN = /^[A-Za-z0-9._-]{1,128}$/;

/** Parse `?session=&root=`: anything that is not a plain id token is dropped, never repaired. */
export function parseBoardFilter(search: string): BoardFilter {
  const q = new URLSearchParams(search.startsWith("?") ? search.slice(1) : search);
  const out: BoardFilter = {};
  const session = q.get("session");
  if (session !== null && FILTER_TOKEN.test(session)) out.session = session;
  const root = q.get("root");
  if (root !== null && FILTER_TOKEN.test(root)) out.root = root;
  if (q.get("pending") === "1") out.pending = true;
  if (q.get("view") === "columns") out.view = "columns";
  const act = q.get("act");
  if (act !== null && FILTER_TOKEN.test(act)) out.act = act;
  return out;
}

/** The query string (no leading `?`, empty for no filter) of a filter; invalid tokens are dropped. */
export function buildBoardFilter(f: BoardFilter): string {
  const q = new URLSearchParams();
  if (f.session !== undefined && FILTER_TOKEN.test(f.session)) q.set("session", f.session);
  if (f.root !== undefined && FILTER_TOKEN.test(f.root)) q.set("root", f.root);
  if (f.pending === true) q.set("pending", "1");
  if (f.view === "columns") q.set("view", "columns");
  if (f.act !== undefined && FILTER_TOKEN.test(f.act)) q.set("act", f.act);
  return q.toString();
}

/** The board URL for a filter (`/dispatch` or `/dispatch?session=...`). */
export function boardHref(f: BoardFilter): string {
  const qs = buildBoardFilter(f);
  return qs ? `/dispatch?${qs}` : "/dispatch";
}

/**
 * The acts a filter keeps. `root`: that chain. `session`: every chain in which
 * the session is a claimed sender or the target of any act (so the answer to a
 * question sits beside the question). No filter keeps everything.
 */
export function filterActs(acts: readonly DispatchAct[], f: BoardFilter): DispatchAct[] {
  let out = acts.slice();
  if (f.pending === true) out = out.filter(isPending);
  if (f.root !== undefined) {
    const root = f.root;
    out = out.filter((a) => a.root === root);
  }
  if (f.session !== undefined) {
    const sid = f.session;
    const roots = new Set<string>();
    for (const a of out) {
      if ((a.actor.kind === "session" && a.actor.id === sid) || a.to?.session_id === sid) roots.add(a.root);
    }
    out = out.filter((a) => roots.has(a.root));
  }
  return out;
}

// ---------------------------------------------------------------------------
// BOARDCOLS - the Columns layout: derived act states grouped into five
// columns, one per question the operator asks of an act. Pure and total.
// ---------------------------------------------------------------------------

export type ColumnId = "waiting" | "queued" | "delivered" | "done" | "closed";

/** Left to right: needs me, not yet delivered, delivered and awaiting its reply, finished, did not happen. */
export const COLUMNS: readonly { id: ColumnId; label: string }[] = [
  { id: "waiting", label: "Waiting for you" },
  { id: "queued", label: "Queued" },
  { id: "delivered", label: "Delivered" },
  { id: "done", label: "Done" },
  { id: "closed", label: "Closed" },
];

/**
 * The column of a derived state. Total: `pending-operator` waits, `queued` queues, `delivered` and `seen`
 * (confirmed or not) are delivered, `replied` is done, and everything else (`refused:*`, `expired`, `cancelled`,
 * `ended`, `unknown`, a state a newer daemon invents) is closed, so no act is ever dropped from the board.
 */
export function columnOf(state: string): ColumnId {
  switch (state) {
    case "pending-operator":
      return "waiting";
    case "queued":
      return "queued";
    case "delivered":
    case "seen":
      return "delivered";
    case "replied":
      return "done";
    default:
      return "closed";
  }
}

/** "for 3 min": how long the act has been in its current state, from the daemon's own `state_at`. */
export function stateAgeText(a: Pick<DispatchAct, "at"> & { state_at?: number }, nowMs: number): string {
  const diff = Math.floor(nowMs / 1000) - (a.state_at ?? a.at);
  if (diff < 60) return "just now"; // also the clamp for a clock that is behind the daemon's
  if (diff < 3600) return `for ${Math.floor(diff / 60)} min`;
  if (diff < 86400) return `for ${Math.floor(diff / 3600)} h`;
  return `for ${Math.floor(diff / 86400)} d`;
}

export const BOARD_VIEW_KEY = "kb.dispatch.view";

/** The browser-local layout choice; storage failures degrade to the List default. */
export function getBoardView(store: { getItem(k: string): string | null } | null = defaultStore()): "columns" | undefined {
  if (store === null) return undefined;
  try {
    return store.getItem(BOARD_VIEW_KEY) === "columns" ? "columns" : undefined;
  } catch {
    return undefined;
  }
}

export function setBoardView(
  view: "columns" | undefined,
  store: { setItem(k: string, v: string): void; removeItem(k: string): void } | null = defaultStore(),
): void {
  if (store === null) return;
  try {
    if (view === "columns") store.setItem(BOARD_VIEW_KEY, "columns");
    else store.removeItem(BOARD_VIEW_KEY);
  } catch {
    // private mode / quota: a convenience, never an error.
  }
}

function defaultStore(): Storage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

/** The layout in force: the URL wins, then the stored choice, then List (undefined). */
export function effectiveView(urlView: "columns" | undefined, stored: "columns" | undefined): "columns" | undefined {
  return urlView ?? stored;
}

export interface ChainSummary {
  root: string;
  /** The root act's sender as shown (the oldest act of the chain when the root is off the page). */
  actor: string;
  /** Acts in the chain other than the root. */
  children: number;
  /** Acts still in flight: pending-operator, queued, delivered or seen. */
  open: number;
  /** Acts Stop chain would cancel: pending-operator or queued. */
  undelivered: number;
  /** The deepest stored depth in the chain. */
  depth: number;
}

const IN_FLIGHT = ["pending-operator", "queued", "delivered", "seen"];

/** One summary per chain root among the board rows, in first-seen order of `acts`. */
export function chainSummaries(acts: readonly DispatchAct[]): ChainSummary[] {
  const byRoot = new Map<string, DispatchAct[]>();
  for (const a of acts) {
    if (!isBoardRow(a)) continue;
    const list = byRoot.get(a.root) ?? [];
    list.push(a);
    byRoot.set(a.root, list);
  }
  const out: ChainSummary[] = [];
  for (const [root, list] of byRoot) {
    const rootAct = list.find((a) => a.id === root) ?? list.slice().sort((x, y) => x.seq - y.seq)[0];
    if (!rootAct) continue;
    const deliverable = list.filter(isDeliverable);
    out.push({
      root,
      actor: senderParts(rootAct).who,
      children: list.filter((a) => a !== rootAct).length,
      open: deliverable.filter((a) => IN_FLIGHT.includes(a.state)).length,
      undelivered: deliverable.filter((a) => a.state === "pending-operator" || a.state === "queued").length,
      depth: list.reduce((m, a) => Math.max(m, a.depth), 0),
    });
  }
  return out;
}

/** The Stop chain dialog's body: how many undelivered acts stop, and what does not stop. */
export function stopChainConfirmBody(undelivered: number, root: string): string {
  const what =
    undelivered === 0
      ? `No act in chain ${root} is waiting to be delivered, so nothing will be cancelled.`
      : undelivered === 1
        ? `This cancels 1 undelivered act in chain ${root}.`
        : `This cancels ${undelivered} undelivered acts in chain ${root}.`;
  return `${what} Acts already delivered are not recalled, and running terminals are NOT killed.`;
}

/** The sessions that have an open (pending-operator or queued) act addressed to them. */
export function controlledSessions(acts: readonly DispatchAct[]): Set<string> {
  const out = new Set<string>();
  for (const a of acts) {
    if (!isDeliverable(a)) continue;
    if (a.state !== "pending-operator" && a.state !== "queued") continue;
    if (a.to?.session_id) out.add(a.to.session_id);
  }
  return out;
}

/** The session's own permission request (never an agent's proposal on one). */
function isOwnPerm(a: DispatchAct): boolean {
  return isPermission(a) && !isPermProposal(a);
}

/** The hook that asked fetches its answer within seconds. One that has not by then is gone (the daemon's own limit). */
const HAND_OVER_SECS = 10;

/** When a decided permission request stops holding its session, in unix ms; null when nothing says. */
export function handOverEnds(a: DispatchAct): number | null {
  if (!isPermission(a) || a.state !== "queued" || a.state_at === undefined) return null;
  return (a.state_at + HAND_OVER_SECS) * 1000;
}

/** Decided, and nobody came for it: the session may ask something else by now, which must stay answerable. */
function handOverLapsed(a: DispatchAct, nowMs: number): boolean {
  const ends = handOverEnds(a);
  return ends !== null && nowMs >= ends;
}

/**
 * The sessions whose permission request the board holds: it waits for the operator, or it is decided and the
 * session was not told yet. Until it is, nothing else may answer.
 */
export function permHeld(acts: readonly DispatchAct[], nowMs: number = Date.now()): Set<string> {
  const out = new Set<string>();
  for (const a of acts) {
    if (!isPermission(a) || (a.state !== "pending-operator" && a.state !== "queued") || handOverLapsed(a, nowMs)) continue;
    if (isOwnPerm(a) && a.actor.id) out.add(a.actor.id);
    if (a.to?.session_id) out.add(a.to.session_id);
  }
  return out;
}

/**
 * Whether the board is where session `sid` gets its answer now: an open act is addressed to it, or the board has
 * its own permission request, decided or not.
 */
export function boardHolds(acts: readonly DispatchAct[], sid: string, nowMs: number = Date.now()): boolean {
  const live = acts.filter((a) => !handOverLapsed(a, nowMs));
  return controlledSessions(live).has(sid) || permHeld(live, nowMs).has(sid);
}

/**
 * The act by which the operator can answer session `sid` on the board NOW: its question, or its permission
 * request. Null when the board has none. Narrower than `boardHolds`, which a message on its way holds too.
 * `kind` is what the session asks by its live row: a card of another kind was left behind by an earlier question.
 */
export function boardAsk(acts: readonly DispatchAct[], sid: string, kind?: RequestKind): string | null {
  const own = acts.find((a) => {
    if (a.kind === "ask") {
      if (kind === "permission" || kind === "plan") return false;
      return a.state === "queued" && (a.question?.questions.length ?? 0) > 0 && a.actor.id === sid;
    }
    if (!isOwnPerm(a) || a.state !== "pending-operator") return false;
    if (kind === "question" && a.answers?.tool !== "AskUserQuestion") return false;
    return a.actor.id === sid || a.to?.session_id === sid;
  });
  return own?.id ?? null;
}

/**
 * PERMCARD: the request on the board that is the question the live row `row` reports: its session's own, waiting, not
 * over, of the same tool. Of more than one (two helpers at once) the one that begins with the reported line, else the
 * oldest. Null when the board has none.
 */
export function boardPermission(
  acts: readonly DispatchAct[],
  row: { session_id: string; tool?: string; line?: string },
  nowMs: number = Date.now(),
): DispatchAct | null {
  const tool = row.tool?.toLowerCase();
  const own = needsYou(acts).filter(
    (a) =>
      isOwnPerm(a) &&
      a.state === "pending-operator" &&
      !isExpiredLocally(a, nowMs) &&
      (a.to?.session_id ?? a.actor.id) === row.session_id &&
      (tool === undefined || a.answers?.tool.toLowerCase() === tool),
  );
  const line = row.line;
  return (line !== undefined ? own.find((a) => a.answers?.args_scrubbed.startsWith(line)) : undefined) ?? own[0] ?? null;
}

/** How long the banner still names a message that arrived. Nothing is left to do about it. */
export const BANNER_DELIVERED_SECS = 60;

/**
 * Whether an act the banner lists is over. A permission request that was delivered had its answer: it gets no reply,
 * so "delivered" is its last state. One nobody came for has lapsed. A message that arrived is named for a minute.
 */
function bannerOver(a: DispatchAct, nowMs: number): boolean {
  if (isPermission(a) && a.state === "delivered") return true;
  if (handOverLapsed(a, nowMs)) return true;
  return a.state === "delivered" && nowMs >= ((a.state_at ?? a.at) + BANNER_DELIVERED_SECS) * 1000;
}

/** The acts the control banner lists for `sid`: addressed to it, in flight and not over, newest first. */
export function bannerActs(acts: readonly DispatchAct[], sid: string, nowMs: number = Date.now()): DispatchAct[] {
  return acts
    .filter(
      (a) =>
        isDeliverable(a) &&
        a.to?.session_id === sid &&
        (a.state === "pending-operator" || a.state === "queued" || a.state === "delivered") &&
        !bannerOver(a, nowMs),
    )
    .sort((x, y) => y.seq - x.seq);
}

/** The one string both the board and the banner show when the caller cannot use the operator routes. */
export const READ_ONLY_TEXT =
  "Read-only: approving, denying, pausing and stopping need the terminal tier ([terminal] enabled) for this caller.";

// ---------------------------------------------------------------------------
// DISP43 - standing permission rules
// ---------------------------------------------------------------------------

/** Longest lifetime of a standing rule, in seconds (the daemon refuses more). */
export const RULE_MAX_SECS = 86_400;

/** The audit-trail phrase of an act a standing rule decided ("allowed by rule d-12"), or null. */
export function ruleDecisionText(a: Pick<DispatchAct, "decided_by_rule">): string | null {
  const d = a.decided_by_rule;
  if (!d) return null;
  return `${d.decision === "allow" ? "allowed" : "denied"} by rule ${d.rule_id}`;
}

/** The tools a rule may name, with the one argument field each carries. */
export const RULE_TOOL_FIELDS: Readonly<Record<RuleTool, "command" | "file_path">> = {
  Bash: "command",
  Write: "file_path",
  Edit: "file_path",
  Read: "file_path",
  MultiEdit: "file_path",
  NotebookEdit: "file_path",
};

/** The create form's state (strings as typed; `ruleBody` turns it into the wire body or says why not). */
export interface RuleForm {
  scopeKind: RuleScopeKind;
  scopeValue: string;
  tool: RuleTool;
  match: RuleMatch;
  effect: RuleEffect;
  pattern: string;
  /** Hours as typed, 1 to 24. */
  hours: string;
  note: string;
}

export const EMPTY_RULE_FORM: RuleForm = {
  scopeKind: "session",
  scopeValue: "",
  tool: "Bash",
  match: "exact",
  effect: "allow",
  pattern: "",
  hours: "1",
  note: "",
};

/** The wire body of a form, or the reason it cannot be sent yet. Never sends more than 24 hours. */
export function ruleBody(f: RuleForm): { ok: true; body: RuleDraftBody } | { ok: false; why: string } {
  const hours = Number(f.hours);
  if (f.hours.trim() === "" || !Number.isFinite(hours) || hours <= 0) {
    return { ok: false, why: "Give the rule a lifetime of 1 to 24 hours." };
  }
  if (hours > RULE_MAX_SECS / 3600) return { ok: false, why: "A rule lives at most 24 hours." };
  if (f.scopeValue.trim() === "") return { ok: false, why: "Name the session, harness or project the rule covers." };
  if (f.pattern === "") return { ok: false, why: "Give the rule a command or path." };
  const note = f.note.trim();
  return {
    ok: true,
    body: {
      scope: { kind: f.scopeKind, value: f.scopeValue.trim() },
      tool: f.tool,
      arg_field: RULE_TOOL_FIELDS[f.tool],
      match: f.match,
      effect: f.effect,
      pattern: f.pattern,
      expires_in_secs: Math.round(hours * 3600),
      ...(note ? { note } : {}),
    },
  };
}

const PREFILL_TOOLS = new Set<string>(["Bash", "Write", "Edit", "Read", "MultiEdit"]);

/**
 * DISPCLEAN: the flag words the daemon appends to a scrubbed Bash argument,
 * read by POSITION (twin of the daemon's `perm_flags`): only a trailing
 * " [sandbox off]", optionally followed by " [background]", counts. A command
 * that mentions the words mid-text is not flagged; one that itself ENDS in the
 * literal reads as flagged, the safe direction.
 */
export function permFlags(args: string): { sandboxOff: boolean; background: boolean } {
  const bg = " [background]";
  const background = args.endsWith(bg);
  const rest = background ? args.slice(0, -bg.length) : args;
  return { sandboxOff: rest.endsWith(" [sandbox off]"), background };
}

/**
 * "Always allow this for...": the form a permission card pre-fills (this session, this tool, the EXACT argument,
 * allow, one hour), or why it cannot. The card holds only the scrubbed argument, so a cut or redacted one is refused:
 * a rule made from it could never match the real request.
 */
export function ruleFormFromPerm(
  a: Pick<DispatchAct, "answers" | "to" | "kind" | "target_unclear">,
): { ok: true; form: RuleForm } | { ok: false; why: string } {
  const ans = a.answers;
  const sid = a.to?.session_id;
  if (!ans || !sid) return { ok: false, why: "This request names no session." };
  if (a.to?.harness === "omp") {
    // An omp request may carry only its one-line summary (the real arguments never reached kb), and the card cannot
    // tell the two apart: a rule made from it could answer a call nobody saw whole.
    return { ok: false, why: "omp requests may arrive without their whole arguments, so no rule is pre-filled from one." };
  }
  if (!PREFILL_TOOLS.has(ans.tool)) return { ok: false, why: "Standing rules cover Bash and file tools only." };
  if (a.target_unclear) return { ok: false, why: "The target of this call is not fully known, so no rule covers it." };
  // DISPFIX3: the daemon appends fixed flag words to a Bash argument; they
  // are not part of the command a rule matches.
  const flags = permFlags(ans.args_scrubbed);
  if (flags.sandboxOff) {
    return { ok: false, why: "A call outside the sandbox is never covered by a standing allow rule." };
  }
  const arg = flags.background ? ans.args_scrubbed.slice(0, -" [background]".length) : ans.args_scrubbed;
  if (arg === "" || arg === "(no arguments)") return { ok: false, why: "The request carries no argument to match." };
  if (arg.endsWith("...[truncated]")) return { ok: false, why: "The argument was cut: a rule needs the whole of it." };
  if (/\[redacted:|\[masked\]/.test(arg)) {
    return { ok: false, why: "The argument holds a redacted secret, which a rule could never match." };
  }
  // The daemon spells an invisible character out as \u{202E}, and never lets an allow rule match one.
  if (/\\u\{[0-9A-F]{4,6}\}/.test(arg)) {
    return { ok: false, why: "The argument holds an invisible character, which no allow rule covers." };
  }
  return {
    ok: true,
    form: { ...EMPTY_RULE_FORM, scopeKind: "session", scopeValue: sid, tool: ans.tool as RuleTool, pattern: arg },
  };
}

/** `59 min`, `2 h 5 min`, `40 s`; `expired` at or past zero. */
export function ruleLeftText(seconds: number): string {
  if (seconds <= 0) return "expired";
  if (seconds < 60) return `${seconds} s`;
  const m = Math.floor(seconds / 60);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60);
  return m % 60 === 0 ? `${h} h` : `${h} h ${m % 60} min`;
}
