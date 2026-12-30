// TERMUI — what a terminal is doing now, as one plain-text line plus a few
// typed facts. Pure: no React, no DOM; the clock is a parameter (of
// `finishedSince` and `describeActivity`). Every word comes from the
// daemon's rows (the pending request, the tool the harness started, the last
// line of the turn, the pane's exit); nothing is read off screen text. Every
// string leaves here as a single trimmed line, for a React text node.

import type { TermRow } from "../../api/terms";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { awaitsAgents, isResuming } from "../../lib/liveSessionLanes";
import { UNSURE_COPY, askFacts } from "../asks";
import { askedByLine, requestLine } from "../needs/needsYou";
import { endedLine, exitText } from "../pause/pauseModel";
import type { RunState, TermActivity } from "./runState";

// eslint-disable-next-line no-control-regex
const BREAKS_RE = /[\s\u0000-\u001f\u007f-\u009f]+/g;

/** One trimmed line, or null when absent or blank. */
function line(v: string | null | undefined): string | null {
  if (typeof v !== "string") return null;
  const s = v.replace(BREAKS_RE, " ").trim();
  return s === "" ? null : s;
}

function finite(v: number | null | undefined): number | null {
  return typeof v === "number" && Number.isFinite(v) ? v : null;
}

function count(v: number | undefined): number {
  return typeof v === "number" && Number.isFinite(v) && v > 0 ? v : 0;
}

/**
 * A terminal that does not answer and whose folder nobody learned: nothing but
 * its id is known. It is filed under the "Not answering" heading (termHub's
 * `UNPLACED_PROJECT`), so its own line must not say the same thing again.
 */
export function isUnplaced(term: TermRow): boolean {
  return term.stale && term.ended === undefined && (term.cwd === null || term.cwd === "");
}

/** The line of a terminal that does not answer but is otherwise known (project, harness, name). */
export const NOT_ANSWERING_LINE = "Not answering";
/** The line of an unplaced one: its heading already says it is not answering. True with or without a remembered name. */
export const NOTHING_KNOWN_LINE = "Nothing else is known about this terminal";
/** The line of a turn that ended while background agents still work. No number: a whole workflow counts as one. */
export const BACKGROUND_WORK_LINE = "Background work running";

type Headline = Pick<TermActivity, "headline" | "source">;

/** How a program ended, as a line of its own. */
function exitLine(code: number | null): string {
  if (code === null) return "Ended";
  if (code === 0) return "Exited cleanly";
  const said = exitText(code);
  return said.charAt(0).toUpperCase() + said.slice(1);
}

/** The runs a session has by itself: the other two are facts of a terminal. */
type LiveRun = Exclude<RunState, "starting" | "ended">;

function liveHeadline(live: LiveStatusRow | null, run: LiveRun, tool: string | null): Headline {
  switch (run) {
    case "needs": {
      if (askFacts(live).unsure) return { headline: UNSURE_COPY, source: "request" };
      const blockedTool = line(live?.blocked_tool);
      const what =
        requestLine(live?.request) ??
        (blockedTool !== null ? `Permission needed: ${blockedTool}` : null) ??
        line(live?.detail_reason) ??
        "Waiting for you";
      // ASKTODO: a subagent's request says who asks first; the request itself follows.
      const asker = line(live?.request?.asked_by);
      const headline = asker === null ? what : `${askedByLine(asker, blockedTool ?? live?.request?.tool)} · ${what}`;
      return { headline, source: "request" };
    }
    case "working":
      return tool !== null
        ? { headline: `Last tool started: ${tool}`, source: "tool" }
        : { headline: "Working", source: "state" };
    case "stalled":
      return tool !== null
        ? { headline: `Quiet since ${tool}`, source: "tool" }
        : { headline: "Working, but quiet for a while", source: "state" };
    case "idle": {
      // Before the last line: that one reads as an answer, and the agent is not done.
      if (live !== null && isResuming(live)) return { headline: BACKGROUND_WORK_LINE, source: "state" };
      const last = line(live?.last_line);
      if (last !== null) return { headline: last, source: "last_line" };
      return { headline: live?.state === "waiting" ? "Waiting for your next prompt" : "Idle", source: "state" };
    }
  }
}

/**
 * The line of a session that is in no terminal of kb, and the unix seconds its state began: the same words a
 * terminal's row says for it.
 */
export function describeLive(live: LiveStatusRow, run: LiveRun): { headline: string; since: number | null } {
  const { headline } = liveHeadline(live, run, line(live.last_tool));
  const asked = run === "needs" ? finite(live.blocked_since_unix) : null;
  return { headline, since: asked ?? finite(live.since_unix) };
}

function headlineOf(term: TermRow, live: LiveStatusRow | null, run: RunState, tool: string | null, nowMs: number): Headline {
  switch (run) {
    case "ended": {
      // The daemon marks every row with `ended` stale: the fact says what happened, `stale` says nothing more.
      if (term.ended !== undefined) {
        const said = endedLine(term, nowMs);
        if (said !== null) return { headline: said, source: "state" };
        return { headline: exitLine(finite(term.exit_code) ?? finite(term.ended.exit_status)), source: "exit" };
      }
      // Shown as ended because its holder does not answer: the pane may still be alive, so no exit to report.
      if (!term.pane_dead && term.stale) {
        return { headline: isUnplaced(term) ? NOTHING_KNOWN_LINE : NOT_ANSWERING_LINE, source: "state" };
      }
      return { headline: exitLine(finite(term.exit_code)), source: "exit" };
    }
    case "starting":
      return { headline: "Waiting for the session to report in", source: "state" };
    default:
      return liveHeadline(live, run, tool);
  }
}

function sinceOf(term: TermRow, live: LiveStatusRow | null, run: RunState, needsSince: number | null): number | null {
  switch (run) {
    case "needs":
      return needsSince;
    case "working":
    case "stalled":
    case "idle":
      return live === null ? null : finite(live.since_unix);
    case "starting":
      return term.started_unix !== null && term.started_unix > 0 ? term.started_unix : null;
    case "ended":
      return null;
  }
}

/**
 * Unix seconds of the turn that ended after `lookedAt` (epoch milliseconds), or null: the turn did not end, or it
 * had when the operator last looked. It is null too while background agents still work (`awaitsAgents`, by
 * `nowUnix`). The row knows no more of what came meanwhile: how many turns or files it was
 * would take a read of the conversation.
 */
export function finishedSince(
  run: RunState,
  live: LiveStatusRow | null,
  lookedAt: number | null,
  nowUnix: number = Date.now() / 1000,
): number | null {
  if (run !== "idle" || live === null || lookedAt === null) return null;
  if (live.state !== "waiting" && live.state !== "cold") return null;
  if (awaitsAgents(live, nowUnix)) return null;
  const ended = finite(live.since_unix);
  return ended !== null && ended * 1000 > lookedAt ? ended : null;
}

/**
 * `run` and `needsSince` are the row's own (see `joinHub`): this never decides
 * a state, it only words the one it is given.
 */
export function describeActivity(
  term: TermRow,
  live: LiveStatusRow | null,
  run: RunState,
  needsSince: number | null,
  nowMs: number = Date.now(),
): TermActivity {
  const tool = line(live?.last_tool);
  const pct = finite(live?.status?.context_pct);
  const bg = live?.background;
  return {
    run,
    ...headlineOf(term, live, run, tool, nowMs),
    since: sinceOf(term, live, run, needsSince),
    tool,
    model: line(live?.status?.model) ?? line(live?.model),
    branch: line(live?.status?.branch),
    contextPct: pct === null ? null : Math.min(100, Math.max(0, pct)),
    costUsd: finite(live?.status?.cost_usd),
    background: bg === undefined ? 0 : count(bg.agent) + count(bg.shell) + count(bg.other),
    exitCode: run === "ended" && term.pane_dead ? finite(term.exit_code) : null,
  };
}
