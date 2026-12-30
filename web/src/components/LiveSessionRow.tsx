// GLANCE3 - one live session in the Now band's "By folder" view: who it is, what state it is in and for how
// long, and, when it is blocked, the real request in the harness's own words.
//
// Read-only by construction. The page sends nothing and answers nothing: the only controls are two links (Open
// terminal, Open session) and a "more" disclosure for a long request. Option chips are plain text, never buttons.
// Every string is rendered as text. A blocked row whose beat carried no request text may read the capture-scoped
// Conversation projection (`deriveNeeds`, the same derivation the terminal's needs strip uses), labelled as such.

import { useState } from "react";
import { Link, useLocation } from "react-router-dom";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { useConversation } from "../hooks/useConversation";
import { useControlledSessions } from "../hooks/useDispatch";
import { boardHref } from "../lib/dispatchBoard";
import { harnessGlyph } from "../lib/sessionChips";
import { relativeAge } from "../lib/time";
import { unsavedNote } from "../lib/unsaved";
import { plainMarkdown } from "../lib/plainMarkdown";
import { MAX_REQUEST_OPTIONS, rowName, rowRequest } from "../lib/liveRowWire";
import {
  backgroundLabel,
  BACKGROUND_TITLE,
  blockedSince,
  isLongWait,
  isPresumedEnded,
  isStalled,
  LAST_TOOL_TITLE,
  lastToolLabel,
  liveHonestyKind,
  liveHonestyLabel,
  liveHonestyTitle,
} from "../lib/liveSessionLanes";
import {
  askedByLine,
  captureMtime,
  deriveNeeds,
  GENERIC_NEEDS_TEXT,
  type NeedsKind,
} from "../terminal/needs/needsYou";
import type { ConversationResult, LiveStatusRow } from "../api/sessions";
import SnoozeControl from "./SnoozeControl";
import SessionTakeLine from "./SessionTakeLine";
import type { SessionTake } from "../lib/slateLanes";
import "../styles/dispatch.css";

export type RequestSource = "hook" | "transcript" | "reason" | "none";

export type RequestView = {
  kind: NeedsKind;
  /** The question or summary; never empty. */
  text: string;
  options: string[];
  tool?: string;
  /** ASKTODO: the subagent that asks. */
  askedBy?: string;
  source: RequestSource;
  /** Unix seconds of the capture a transcript-sourced request was read from. */
  asOf?: number;
  /** A permission whose text the harness did not send: the row says so instead of showing an empty box. */
  noPromptText: boolean;
};

/**
 * The request a blocked row shows. Order: the beat's own `request` (when it has text), the capture-scoped
 * Conversation projection (only a capture at least as new as the block), the beat's reason, then a generic
 * line. `null` for a row that is not blocked: a request is never invented for one.
 */
/** Blocked means working or stalled with the flag; a presumed_ended row keeps the sticky flag but its claim ended. */
export function isRowBlocked(row: Pick<LiveStatusRow, "state" | "blocked">): boolean {
  return row.blocked === true && (row.state === "working" || row.state === "stalled");
}

export function resolveRequest(row: LiveStatusRow, conv: ConversationResult | undefined): RequestView | null {
  if (!isRowBlocked(row)) return null;
  const req = rowRequest(row);
  const tool = req?.tool ?? row.blocked_tool;
  const toolPart = { ...(tool ? { tool } : {}), ...(req?.asked_by ? { askedBy: req.asked_by } : {}) };
  const hookText = req?.question ?? req?.summary;
  if (req && hookText) {
    return {
      kind: req.kind,
      text: hookText,
      options: (req.options ?? []).slice(0, MAX_REQUEST_OPTIONS),
      ...toolPart,
      source: "hook",
      noPromptText: false,
    };
  }
  const needs = deriveNeeds(row, conv);
  if (needs && needs.source === "capture") {
    const asOf = conv?.kind === "ok" ? captureMtime(conv.conversation.capture_gen) : null;
    return {
      kind: needs.kind,
      text: needs.text,
      options: needs.options.slice(0, MAX_REQUEST_OPTIONS),
      ...(tool ? { tool } : {}),
      source: "transcript",
      ...(asOf !== null ? { asOf } : {}),
      noPromptText: false,
    };
  }
  const kind: NeedsKind = req ? req.kind : needs?.kind ?? "attention";
  const noPromptText = kind === "permission";
  const reason = row.detail_reason?.trim();
  if (reason) {
    return { kind, text: reason, options: [], ...toolPart, source: "reason", noPromptText };
  }
  return { kind, text: GENERIC_NEEDS_TEXT, options: [], ...toolPart, source: "none", noPromptText };
}

const STATE_LABEL: Record<string, string> = {
  working: "working",
  stalled: "working",
  waiting: "waiting",
  cold: "waiting",
  finished: "finished",
  presumed_ended: "presumed ended",
};

/** The shape beside the state's word. A blocked row asks, whatever else its state says. */
const STATE_MARK: Record<LiveStatusRow["state"], StateMarkState> = {
  working: "working",
  stalled: "stalled",
  waiting: "idle",
  cold: "idle",
  finished: "ended",
  presumed_ended: "ended",
};

function stateLabel(row: LiveStatusRow): string {
  return isRowBlocked(row)
    ? "needs you"
    : (STATE_LABEL[row.state] ?? row.state);
}

/** `you`, `agent` or `you · tool: X`; a finished row waits for nothing. */
export function waitingFor(row: LiveStatusRow, req: RequestView | null): string | null {
  if (row.state === "finished" || row.state === "presumed_ended") return null;
  if (isRowBlocked(row)) return req?.kind === "permission" && req.tool ? `you · tool: ${req.tool}` : "you";
  return row.holder === "agent" ? "agent" : "you";
}

const LONG_TEXT = 200;

export default function LiveSessionRow({
  row,
  now,
  terminalAdmitted,
  phone,
  anchorId,
  takes,
}: {
  row: LiveStatusRow;
  now: number;
  terminalAdmitted: boolean;
  phone: boolean;
  /** The element id the Header chip's deep links resolve to (`kb-now-blocked`, …), on the first matching row. */
  anchorId?: string;
  /** Live slate takes by exact session id. */
  takes?: ReadonlyMap<string, SessionTake>;
}) {
  const location = useLocation();
  const [open, setOpen] = useState(false);
  // DISP24: one shared query for the whole band; it runs only once the dispatch probe answered 200.
  const controlled = useControlledSessions().has(row.session_id);
  const blocked = isRowBlocked(row);
  // The Conversation read is made only for a blocked row whose beat carried no request text (finite
  // staleTime Infinity, bridge-invalidated: one fetch per such row, never a poll).
  const beatReq = rowRequest(row);
  const needsTranscript = blocked && !(beatReq?.question ?? beatReq?.summary);
  const conv = useConversation(needsTranscript ? row.session_id : undefined);
  const req = resolveRequest(row, needsTranscript ? conv.data : undefined);
  const name = rowName(row);
  const pageTo = `/sessions/${encodeURIComponent(row.session_id)}`;
  const from = location.pathname + location.search;
  const honesty = liveHonestyKind(row);
  const presumed = honesty === "presumed";
  const ageFrom = blocked ? blockedSince(row) : row.since_unix;
  const branch = row.status?.branch?.trim();
  const unsaved = unsavedNote(row.status?.save, now);
  const lastTool =
    row.holder === "agent" && !blocked && (row.state === "working" || row.state === "stalled" || isPresumedEnded(row))
      ? lastToolLabel(row, now)
      : null;
  const background = row.state === "waiting" ? backgroundLabel(row) : null;
  const lastLine = row.last_line ? plainMarkdown(row.last_line) : "";
  const waiting = waitingFor(row, req);
  const long = req !== null && (req.text.length > LONG_TEXT || req.text.includes("\n"));
  const showTerm = Boolean(row.term) && terminalAdmitted;
  const take = takes?.get(row.session_id);

  return (
    <li
      id={anchorId}
      className={`kb-nowf__row${presumed ? " is-presumed" : ""}${blocked ? " is-blocked" : ""}${phone ? " is-phone" : ""}${take ? " has-take" : ""}`}
      data-testid="nowf-row"
      data-live-state={row.state}
      data-blocked={blocked ? "" : undefined}
    >
      <div className="kb-nowf__line1">
        <span className="kb-nowf__harness" title={row.harness} aria-hidden="true">
          {harnessGlyph(row.harness)}
        </span>
        <span
          className={`kb-nowf__name${name.fallback ? " is-fallback" : ""}`}
          data-testid="nowf-name"
          data-name-fallback={name.fallback ? "" : undefined}
          title={name.fallback ? "no name yet: the folder and a short id" : name.text}
        >
          {name.text}
        </span>
        <span className="kb-nowf__chip kb-nowf__chip--state" data-testid="nowf-state">
          <StateMark state={blocked ? "needs" : STATE_MARK[row.state]} decorative />
          {stateLabel(row)}
          <span className="kb-nowf__age" title="time in this state">
            {" · "}
            {relativeAge(ageFrom, now)}
          </span>
        </span>
        {branch && (
          <span className="kb-nowf__chip kb-nowf__chip--branch" data-testid="nowf-branch" title="branch">
            {branch}
          </span>
        )}
        {isStalled(row) && !blocked && (
          <span className="kb-nowf__chip kb-nowf__chip--doubt" data-testid="nowf-stalled">
            stalled?
          </span>
        )}
        {unsaved && (
          <span className="kb-nowf__chip kb-nowf__chip--doubt" data-testid="nowf-unsaved" title={unsaved.text}>
            {unsaved.label}
          </span>
        )}
        {isLongWait(row) && (
          <span className="kb-nowf__chip kb-nowf__chip--doubt" data-testid="nowf-longwait">
            long wait
          </span>
        )}
        {honesty && (
          <span
            className="kb-nowf__chip kb-nowf__chip--honesty"
            data-testid="nowf-honesty"
            data-kb-live-honesty={honesty}
            title={liveHonestyTitle(honesty)}
          >
            {liveHonestyLabel(honesty)}
          </span>
        )}
        {controlled && (
          <Link
            to={boardHref({ session: row.session_id })}
            className="kb-dispatch-controlled"
            data-testid="nowf-controlled"
            title="Acts from another actor wait to be delivered to this session"
          >
            controlled
          </Link>
        )}
      </div>

      <SessionTakeLine take={take} now={now} />

      {req && (
        <div className="kb-nowf__request" data-testid="nowf-request" data-request-source={req.source}>
          <div className="kb-nowf__request-head">
            <span className={`kb-nowf__kind kb-nowf__kind--${req.kind}`} data-testid="nowf-kind">
              {req.kind}
            </span>
            {req.askedBy ? (
              <span className="kb-nowf__tool" data-testid="nowf-request-asker">
                {askedByLine(req.askedBy, req.tool)}
              </span>
            ) : (
              req.tool && (
                <span className="kb-nowf__tool" data-testid="nowf-request-tool">
                  {req.kind === "permission" ? `permission: ${req.tool}` : req.tool}
                </span>
              )
            )}
          </div>
          <p
            className={`kb-nowf__request-text${open || !long ? "" : " is-clamped"}`}
            data-testid="nowf-request-text"
          >
            {req.text}
          </p>
          {long && (
            <button
              type="button"
              className="kb-nowf__more"
              aria-expanded={open}
              data-testid="nowf-request-more"
              onClick={() => setOpen((o) => !o)}
            >
              {open ? "less" : "more"}
            </button>
          )}
          {req.options.length > 0 && (
            <ul className="kb-nowf__options" data-testid="nowf-options" aria-label="options the harness offered">
              {req.options.map((o, i) => (
                <li key={i} className="kb-nowf__option" data-testid="nowf-option">
                  {o}
                </li>
              ))}
            </ul>
          )}
          {req.noPromptText && (
            <span className="kb-nowf__note" data-testid="nowf-no-prompt-text">
              this harness did not send the prompt text
            </span>
          )}
          {req.source !== "none" && (
            <span className="kb-nowf__source" data-testid="nowf-request-source">
              {req.source === "hook"
                ? "from the hook"
                : req.source === "transcript"
                  ? req.asOf !== undefined
                    ? `from the transcript, as of ${relativeAge(req.asOf, now)} ago`
                    : "from the transcript"
                  : "from the beat"}
            </span>
          )}
        </div>
      )}

      {unsaved && (
        <div className="kb-nowf__line2">
          <span className="kb-nowf__note" data-testid="nowf-unsaved-note">
            {unsaved.text}
          </span>
        </div>
      )}

      {(lastTool || lastLine || background || waiting) && (
        <div className="kb-nowf__line2">
          {lastTool ? (
            <span className="kb-nowf__doing" data-testid="nowf-doing" title={`${lastTool} (${LAST_TOOL_TITLE})`}>
              {lastTool}
            </span>
          ) : (
            lastLine && (
              <span className="kb-nowf__doing kb-nowf__clamp2" data-testid="nowf-doing" title={lastLine}>
                {lastLine}
              </span>
            )
          )}
          {background && (
            <span className="kb-nowf__bg" data-testid="nowf-background" title={BACKGROUND_TITLE}>
              {background}
            </span>
          )}
          {waiting && (
            <span className="kb-nowf__waiting" data-testid="nowf-waiting">
              waiting for {waiting}
            </span>
          )}
        </div>
      )}

      <div className="kb-nowf__links">
        <Link
          to={pageTo}
          state={{ from }}
          className="kb-nowf__link kb-nowf__link--session"
          data-testid="nowf-open-session"
        >
          Open session
        </Link>
        {showTerm && (
          <Link
            to={`${pageTo}#sec-terminal`}
            state={{ from }}
            className="kb-nowf__link kb-nowf__link--term"
            data-testid="nowf-open-terminal"
          >
            Open terminal
          </Link>
        )}
        <SnoozeControl row={row} />
      </div>
    </li>
  );
}
