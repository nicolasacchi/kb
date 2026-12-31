// CONVNEED / ASKBAR - the bar of the open terminal that says its agent waits. Derived from the shared live-status
// query and, only while something is asked, the shared Conversation query (the pending question) and the shared
// Dispatch reads (whether the board has it). No new route, stream or poll; nothing is read from terminal bytes.
// Text is rendered as text nodes. The bar is state, not an event: it unmounts the moment nothing is asked.
//
// Computer: ONE line (the shared `Notice`; the whole text is its title) and one main button. "Go to the question"
// gives the keyboard to the terminal, where the question is answered; while the Dispatch board has the question the
// button opens the board. "Show in Conversation" stands beside it only while a capture holds the question. It cannot
// be dismissed. Phone (PHONEMIN): one compact line; Show opens the whole text, Dismiss hides this one question
// (browser memory only); it is out of sight while the conversation view or the More sheet is open (needsYou.css).
//
// A permission (PERMCARD) is named by the sentence of its card, and the phone's Show opens that card without its
// answers: they are in the dock under it, and on the computer in the terminal under the bar.
//
// It says no more than kb knows: a question that may have been answered is "May still be waiting for you", in a quiet
// tone, and with no connection it only says when the question came. Every press asks first whether the question
// still stands (`useAskJump`). No xterm import.

import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { Notice } from "@kb/ui/Notice";
import type { LiveStatusRow } from "../../api/sessions";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useConversation } from "../../hooks/useConversation";
import { useBoardAsk } from "../../hooks/useDispatch";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import { PermissionCard } from "../../components/permission/PermissionCard";
import { rowRequest } from "../../lib/liveRowWire";
import { HARD_ACT_WORDS } from "../../lib/permissionActs";
import { factsOfRow, type PermissionFacts } from "../../lib/permissionWords";
import { AskBrowserButton } from "../browser/BrowserDoor";
import { askFocus } from "../focusIntent";
import { useTermRail } from "../rail/context";
import { UNSURE_WORDS, moreWords, rowAsks } from "./askFacts";
import { CHECKED_MS } from "./stillAsking";
import { NEEDS_KIND_LABEL, askedByLine, asksPermission, deriveNeeds, firstLine, needsKey, type NeedsSource, type NeedsYou } from "./needsYou";
import { useAskJump } from "./useAskJump";
import "./needsYou.css";

export const FRESH_CAPTURE = "From the last capture";
export const FRESH_REQUEST = "Reported live by the session";
export const FRESH_PENDING = "Question text appears after the next capture";

const FRESH: Record<NeedsSource, string> = {
  capture: FRESH_CAPTURE,
  request: FRESH_REQUEST,
  beat: FRESH_PENDING,
  none: FRESH_PENDING,
};

/** Asks the operator dismissed on a phone, by `needsKey`. Module memory: gone on reload, never stored. */
const dismissed = new Set<string>();

/** Test hook: forget every dismissal. */
export function resetNeedsDismissedForTests(): void {
  dismissed.clear();
}

function Body({ needs, permission }: { needs: NeedsYou; permission: PermissionFacts | null }): ReactElement {
  return (
    <div className="kb-needs__main">
      {permission !== null ? (
        <PermissionCard facts={permission} answers={[]} unsure={needs.unsure ? `${UNSURE_WORDS}.` : undefined} text={{ testId: "needs-you-text" }} />
      ) : (
        <Asked needs={needs} />
      )}
      {needs.lastLine ? (
        <p className="kb-needs__last" data-testid="needs-you-last">
          {needs.lastLine}
        </p>
      ) : null}
      <p className="kb-needs__fresh" data-testid="needs-you-fresh">
        {FRESH[needs.source]}
      </p>
    </div>
  );
}

function Asked({ needs }: { needs: NeedsYou }): ReactElement {
  return (
    <>
      <p className="kb-needs__label">
        <span>{needs.unsure ? UNSURE_WORDS : NEEDS_KIND_LABEL[needs.kind]}</span>
        {needs.askedBy ? (
          <span className="kb-needs__tool" data-testid="needs-you-asker">
            {askedByLine(needs.askedBy, needs.tool)}
          </span>
        ) : needs.tool ? (
          <span className="kb-needs__tool" data-testid="needs-you-tool">
            {needs.tool}
          </span>
        ) : null}
      </p>
      <p className="kb-needs__text" data-testid="needs-you-text">
        {needs.text}
      </p>
      {needs.options.length > 0 ? (
        <p className="kb-needs__opts" data-testid="needs-you-options">
          {needs.options.join(" / ")}
        </p>
      ) : null}
    </>
  );
}

/** "14:05"; with the day before it when that is not today. */
export function askedAt(sinceUnix: number | undefined, nowMs: number): string {
  if (sinceUnix === undefined) return "It asked earlier.";
  const at = new Date(sinceUnix * 1000);
  const two = (n: number): string => String(n).padStart(2, "0");
  const time = `${two(at.getHours())}:${two(at.getMinutes())}`;
  const today = new Date(nowMs).toDateString() === at.toDateString();
  return `It asked at ${today ? "" : `${at.getFullYear()}-${two(at.getMonth() + 1)}-${two(at.getDate())} `}${time}.`;
}

/** Everything the one line says, for its title. */
function wholeText(needs: NeedsYou, permission: PermissionFacts | null): string {
  if (permission !== null) {
    return [
      ...(needs.unsure ? [`${UNSURE_WORDS}.`] : []),
      permission.says,
      ...(permission.text !== undefined ? [permission.text] : []),
      ...permission.acts.map((a) => HARD_ACT_WORDS[a]),
      ...permission.notes,
      ...(needs.more !== undefined ? [moreWords(needs.more)] : []),
    ].join("\n");
  }
  return [
    needs.unsure ? UNSURE_WORDS : NEEDS_KIND_LABEL[needs.kind],
    ...(needs.askedBy ? [askedByLine(needs.askedBy, needs.tool)] : []),
    needs.text,
    ...(needs.options.length > 0 ? [needs.options.join(" / ")] : []),
    ...(needs.more !== undefined ? [moreWords(needs.more)] : []),
  ].join("\n");
}

function Line({ needs, permission }: { needs: NeedsYou; permission: PermissionFacts | null }): ReactElement {
  const line = firstLine(permission?.text ?? (permission !== null && needs.source === "none" ? "" : needs.text));
  if (permission !== null) {
    return (
      <>
        <span className="kb-needs__line-kind">{needs.unsure ? UNSURE_WORDS : permission.says}</span>
        {line ? <span className="kb-needs__line-text"> · {line}</span> : null}
      </>
    );
  }
  return (
    <>
      <span className="kb-needs__line-kind">{needs.unsure ? UNSURE_WORDS : NEEDS_KIND_LABEL[needs.kind]}</span>
      {needs.askedBy ? <span className="kb-needs__line-text"> · {askedByLine(needs.askedBy, needs.tool)}</span> : null}
      {line ? <span className="kb-needs__line-text"> · {line}</span> : null}
    </>
  );
}

/** "and 2 more": beside the line, so a long question does not cut it off. */
function More({ needs }: { needs: NeedsYou }): ReactElement | null {
  if (needs.more === undefined) return null;
  return (
    <span className="kb-needs__more" data-testid="needs-you-more">
      {moreWords(needs.more)}
    </span>
  );
}

/** The bar's buttons. When they go while one of them has the focus, `onLost` runs once they are gone. */
function Buttons({ onLost, children }: { onLost: () => void; children: ReactNode }): ReactElement {
  const ref = useRef<HTMLSpanElement>(null);
  const lost = useRef(onLost);
  lost.current = onLost;
  useLayoutEffect(() => {
    const at = ref.current;
    return () => {
      if (at?.contains(document.activeElement)) queueMicrotask(() => lost.current());
    };
  }, []);
  return (
    <span ref={ref} className="kb-needs__acts">
      {children}
    </span>
  );
}

interface AskingProps {
  row: LiveStatusRow;
  sid: string;
  termId: string;
  phone: boolean;
  offline: boolean;
  onJump: () => void;
  onTerminal: (() => void) | undefined;
  onLost: () => void;
}

function Asking({ row, sid, termId, phone, offline, onJump, onTerminal, onLost }: AskingProps): ReactElement | null {
  // The question whose whole text is open (phone); a different one starts collapsed again.
  const [openKey, setOpenKey] = useState<string | null>(null);
  /**
   * The question that a press found answered: it is off the page before its row says so. Not for long: a row that goes
   * on asking is believed again, since the look at the screen can have been wrong.
   */
  const [goneKey, setGoneKey] = useState<string | null>(null);
  useEffect(() => {
    if (goneKey === null) return;
    const timer = window.setTimeout(() => setGoneKey(null), CHECKED_MS);
    return () => window.clearTimeout(timer);
  }, [goneKey]);
  const [, bump] = useState(0);
  const conv = useConversation(sid);
  const boardAct = useBoardAsk(sid, rowRequest(row)?.kind);
  const needs = useMemo(() => deriveNeeds(row, conv.data), [row, conv.data]);
  const permission = useMemo(() => (asksPermission(row) ? factsOfRow(row, row.harness) : null), [row]);
  // The words may change while the question stays the same one (a capture brings its text): its block names it.
  const askKey = `${row.blocked_since_unix ?? ""}|${row.request?.summary ?? row.request?.question ?? ""}`;
  const jump = useAskJump({
    termId,
    sid,
    boardAct,
    phone,
    toConversation: onJump,
    onTerminal,
    onAnswered: () => setGoneKey(askKey),
  });
  if (!needs || goneKey === askKey) return null;
  const key = needsKey(needs, sid);
  if (phone && dismissed.has(key)) return null;
  const common = {
    "aria-label": "Needs you",
    "data-testid": "needs-you",
    "data-kind": needs.kind,
    "data-source": needs.source,
  } as const;
  const doubt = offline ? "offline" : needs.unsure ? "unsure" : undefined;
  const marks = doubt === undefined ? common : { ...common, "data-doubt": doubt };
  if (offline) {
    const said = `Not connected. ${askedAt(needs.sinceUnix, Date.now())}`;
    return phone ? (
      <section className="kb-needs kb-needs--phone" {...marks}>
        <div className="kb-needs__bar">
          <p className="kb-needs__line" role="status" data-testid="needs-you-line">
            {said}
          </p>
        </div>
      </section>
    ) : (
      <div className="kb-needs-desk">
        <Notice tone="info" className="kb-needs-desk__strip" attrs={marks}>
          <span data-testid="needs-you-line">{said}</span>
        </Notice>
      </div>
    );
  }
  const wait = jump.busy === null ? {} : { "aria-disabled": true };
  const busyOn = (on: boolean): object => (on ? { ...wait, "aria-busy": true } : wait);
  const onBoard = boardAct !== null;
  // Only a capture has a turn to show, and only while the question is there to be found.
  const captured = needs.source === "capture" && !onBoard && !needs.unsure;
  const toBoard = (cls: string): ReactElement => (
    <button
      type="button"
      className={cls}
      data-testid="needs-you-dispatch"
      {...busyOn(jump.busy === "board")}
      onClick={(e) => jump.go(e, "board")}
    >
      Answer on Dispatch
    </button>
  );
  const toTurn = (cls: string): ReactElement => (
    <button
      type="button"
      className={cls}
      data-testid="needs-you-jump"
      {...busyOn(jump.busy === "conversation")}
      onClick={(e) => jump.go(e, "conversation")}
    >
      Show in Conversation
    </button>
  );
  if (!phone) {
    return (
      <div className="kb-needs-desk">
        <Notice
          tone={needs.unsure ? "info" : "warn"}
          className="kb-needs-desk__strip"
          attrs={{ ...marks, title: wholeText(needs, permission) }}
          actions={
            <Buttons onLost={onLost}>
              <More needs={needs} />
              <AskBrowserButton termId={termId} text={needs.text} className="kb-needs__dbtn" />
              {captured ? toTurn("kb-needs__dbtn") : null}
              {onBoard ? (
                toBoard("kb-needs__dbtn kb-needs__dbtn--go")
              ) : (
                <button
                  type="button"
                  className="kb-needs__dbtn kb-needs__dbtn--go"
                  data-testid="needs-you-go"
                  {...busyOn(jump.busy === "terminal")}
                  onClick={(e) => jump.go(e, "terminal")}
                >
                  {needs.unsure ? "Look at the terminal" : "Go to the question"}
                </button>
              )}
            </Buttons>
          }
        >
          <span data-testid="needs-you-line">
            <Line needs={needs} permission={permission} />
          </span>
        </Notice>
      </div>
    );
  }
  const expanded = openKey === key;
  return (
    <section className="kb-needs kb-needs--phone" data-expanded={expanded ? "1" : "0"} {...marks}>
      <div className="kb-needs__bar">
        <p className="kb-needs__line" data-testid="needs-you-line">
          <Line needs={needs} permission={permission} />
        </p>
        <More needs={needs} />
        <button
          type="button"
          className="kb-needs__btn"
          data-testid="needs-you-toggle"
          aria-expanded={expanded}
          {...(expanded ? {} : busyOn(jump.busy === "none"))}
          onClick={(e) => {
            if (expanded) setOpenKey(null);
            else jump.go(e, "none", () => setOpenKey(key));
          }}
        >
          {expanded ? "Hide" : "Show"}
        </button>
        <button
          type="button"
          className="kb-needs__btn kb-needs__btn--icon"
          data-testid="needs-you-dismiss"
          aria-label="Dismiss this notice"
          title="Dismiss"
          onClick={() => {
            dismissed.add(key);
            bump((n) => n + 1);
          }}
        >
          <Icon.X aria-hidden="true" />
        </button>
      </div>
      <AskBrowserButton termId={termId} text={needs.text} className="kb-needs__jump" />
      {expanded ? (
        <>
          <Body needs={needs} permission={permission} />
          {onBoard ? toBoard("kb-needs__jump") : null}
          {captured ? toTurn("kb-needs__jump") : null}
        </>
      ) : null}
    </section>
  );
}

/** `onJump` opens the Conversation tab on the turn that asks; `onTerminal` puts this terminal in front (a split's pane). */
export function NeedsYouBanner({ onJump, onTerminal }: { onJump: () => void; onTerminal?: () => void }): ReactElement | null {
  // BINDFIX: a presumed (hinted) session never raises the bar: a guessed "needs you" is worse than none.
  const { termId, sid: railSid, presumed } = useTermRail();
  const phone = usePhonePanel();
  const sid = presumed ? undefined : railSid;
  // SNOOZE: no bar while the bound session is snoozed; it returns on wake.
  const { rows, error } = useLiveSessions();
  const { attentionRows } = useSnoozedRows(rows);
  const row = sid ? attentionRows.find((r) => r.session_id === sid) : undefined;
  const here = useRef(true);
  useLayoutEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);
  // The bar went from under the keyboard: what is typed next is for the terminal.
  const onLost = (): void => {
    if (here.current && !phone && document.activeElement === document.body) askFocus(termId);
  };
  if (sid === undefined || !rowAsks(row)) return null;
  return (
    <Asking
      key={sid}
      row={row}
      sid={sid}
      termId={termId}
      phone={phone}
      offline={error === true}
      onJump={onJump}
      onTerminal={onTerminal}
      onLost={onLost}
    />
  );
}
