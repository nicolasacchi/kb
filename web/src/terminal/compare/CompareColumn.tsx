// One terminal on the page that compares answers: who it is and how it stands, the answer in a box that scrolls by
// itself, and under it what can be done with it. A terminal that asks something shows what it asks, one that ended or
// cannot be read says why.

import { memo, useId, useMemo, useState, type CSSProperties, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { toast } from "../../lib/toast";
import { ConvPhoneContext } from "../convview/ConvIcon";
import { ConvMarkdown } from "../convview/ConvMarkdown";
import { copyTextOk } from "../convview/ConvText";
import { EMPTY_CTX, type LinkCtx } from "../convview/convLinks";
import { SaveAnswerSheet, type AnswerToSave } from "../convview/save/SaveAnswerSheet";
import { ConvGrowingContext } from "../convview/tailContext";
import { UNFINISHED, WRITING_CUT } from "../convview/tailText";
import type { TailPace } from "../../hooks/useConvTail";
import { askFocus, byTouch, dropFocusIntent, focusOnOpen, pressOf } from "../focusIntent";
import { agentName } from "../harnessCaps";
import { RunBadge } from "../hub/RunBadge";
import { opensHere } from "../hub/railModel";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { resultNote } from "../many/manyModel";
import { PermissionCard } from "../../components/permission/PermissionCard";
import { factsOfRow } from "../../lib/permissionWords";
import { asksPermission, deriveNeeds } from "../needs/needsYou";
import { chooseView } from "../openAs";
import { endedLine } from "../pause/pauseModel";
import { sourceNote } from "../review/ReviewAnswer";
import { useAskAgain } from "./askStore";
import type { Asked, ColumnName } from "./compareModel";
import { useCompareAnswer, type CompareAnswer } from "./useCompareAnswer";
import "../convview/convview.css";
import "../convview/convphone.css";

export interface CompareColumnProps extends ColumnName {
  id: string;
  /** The session whose conversation it shows; undefined when none is known. */
  sid: string | undefined;
  /** Null: the terminal is not in the list any more. */
  row: HubRow | null;
  /** The question; null when this browser does not know it. */
  question: Asked | null;
  /** The question was sent to this terminal. */
  asked: boolean;
  now: number;
  phone: boolean;
  /** Out of sight on a phone: nothing in it takes the focus. */
  away: boolean;
  look: CSSProperties;
  pace: TailPace;
  /** The keyboard or the pointer went into it. */
  onHere: (id: string) => void;
  onScrolled: (box: HTMLElement) => void;
}

function Note({ children, id }: { children: ReactNode; id: string }): ReactElement {
  return (
    <p className="kb-compare__note" data-testid={id}>
      {children}
    </p>
  );
}

/** What the agent asks, and the way to where it is answered. */
function Asks({ row }: { row: HubRow }): ReactElement {
  const { id, harness } = row.term;
  const needs = deriveNeeds(row.live ?? undefined, undefined);
  const permission = needs !== null && row.live !== null && asksPermission(row.live) ? factsOfRow(row.live, harness) : null;
  return (
    <div className="kb-compare__asks" data-testid="compare-asks">
      <p className="kb-compare__askhead">
        <Icon.Warn aria-hidden="true" width={16} height={16} />
        {agentName(harness)} asks you something
      </p>
      {permission !== null ? (
        <PermissionCard facts={permission} answers={[]} text={{ testId: "compare-asks-text" }} />
      ) : (
        <p dir="auto">{needs?.text ?? row.activity.headline}</p>
      )}
      {needs !== null && needs.options.length > 0 ? (
        <ul>
          {needs.options.map((option, i) => (
            <li key={i} dir="auto">
              {option}
            </li>
          ))}
        </ul>
      ) : null}
      <Link
        className="kb-compare__btn"
        data-testid="compare-answer"
        to={buildHubUrl({ id })}
        state={FROM_HUB_STATE}
        onClick={(e) => {
          if (opensHere(e)) chooseView(id, "terminal");
          focusOnOpen(e, id);
        }}
      >
        Answer it in the terminal
      </Link>
    </div>
  );
}

const AnswerText = memo(function AnswerText({ text, growing, sid, id, phone, look }: { text: string; growing: boolean; sid: string; id: string; phone: boolean; look: CSSProperties }): ReactElement {
  const ctx = useMemo<LinkCtx>(() => ({ ...EMPTY_CTX, sid }), [sid]);
  return (
    <ConvPhoneContext.Provider value={phone}>
      <ConvGrowingContext.Provider value={growing}>
        <div className="kb-convview kb-compare__text" data-testid="compare-text" data-phone={phone ? "" : undefined} style={look}>
          <ConvMarkdown text={text} ctx={ctx} hitKey={`compare:${id}`} />
        </div>
      </ConvGrowingContext.Provider>
    </ConvPhoneContext.Provider>
  );
});

/** Why the text is not simply the answer to the question. */
function whyOther(a: CompareAnswer, question: Asked | null, asked: boolean, working: boolean): string | null {
  if (a.later) return "The conversation went on after this answer.";
  if (question === null || a.found || a.text === null) return null;
  if (!asked) return "This question was not sent here. This is the last answer.";
  if (working) return "Your question does not show in this conversation yet. This is the newest text.";
  return "Your question was not found in this conversation. This is the last answer.";
}

/** Why there is no text. */
function whyNone(row: HubRow | null, a: CompareAnswer): string {
  if (row?.run === "working" || row?.run === "stalled") {
    const { source, headline } = row.activity;
    return `${agentName(row.term.harness)} has written no text yet.${source === "tool" ? ` ${headline}.` : ""}`;
  }
  if (a.found) return "The agent wrote no text for this question. Open the terminal to see what it did.";
  return "kb has no text of this conversation yet.";
}

/** Why nothing more comes from a terminal that is over. */
function whyOver(row: HubRow, now: number): string {
  const { term, activity } = row;
  if (term.stale && !term.pane_dead && term.ended === undefined) return "This terminal does not answer now. Open it to see whether it still runs.";
  return `This terminal has ended. ${endedLine(term, now) ?? activity.headline}.`;
}

export const CompareColumn = memo(function CompareColumn(p: CompareColumnProps): ReactElement {
  const { id, sid, row, name, hint, question, asked, now, phone } = p;
  const headId = useId();
  const a = useCompareAnswer({ termId: id, sid, row, asked: asked ? question : null, now, pace: p.pace });
  const sent = useAskAgain((s) => (s.sentAt >= (question?.at ?? 0) ? s.results.get(id) : undefined));
  const [saving, setSaving] = useState<AnswerToSave | null>(null);
  const full = hint === null ? name : `${name}, ${hint}`;
  const ended = row?.run === "ended";
  const { model } = row?.activity ?? { model: null };

  let body: ReactElement | null;
  if (sid === undefined) {
    const why = ended ? "kb does not know its session, so it cannot show the answer." : "No session is linked to this terminal, so kb cannot read its answer. Open the terminal to read it.";
    body = row === null ? null : <Note id="compare-unbound">{why}</Note>;
  } else if (a.state === "loading") body = <LoadingRows rows={4} rowHeight="2em" label={`Loading the answer of ${full}`} />;
  else if (a.state === "failed") {
    body = (
      <p className="kb-compare__note" role="alert" data-testid="compare-failed">
        The answer could not be read.{" "}
        <button type="button" className="kb-compare__btn" onClick={a.retry}>
          Try again
        </button>
      </p>
    );
  } else if (a.state === "waiting") body = <Note id="compare-waiting">The question is sent. The agent has not begun its answer.</Note>;
  else {
    const other = whyOther(a, question, asked, row?.run === "working");
    const older = a.missing === "old" ? sourceNote({ source: "old", captured: a.captured }, now) : null;
    body = (
      <>
        {other !== null ? <Note id="compare-other">{other}</Note> : null}
        {older !== null ? <Note id="compare-old">{older}</Note> : null}
        {a.missing === "terminal" ? <Note id="compare-hidden">What the agent writes now is only in the terminal.</Note> : null}
        {a.text === null ? (
          <Note id="compare-notext">{whyNone(row, a)}</Note>
        ) : (
          <AnswerText text={a.text} growing={a.growing} sid={sid} id={id} phone={phone} look={p.look} />
        )}
        {a.text !== null && a.growing ? <Note id="compare-growing">{a.cut ? WRITING_CUT : `This answer is ${UNFINISHED}.`}</Note> : null}
      </>
    );
  }

  const text = sid !== undefined && a.state === "ready" ? a.text : null;
  const off = text === null || a.growing;
  const offTitle = text === null ? "There is no answer yet" : "This answer is not finished";
  const openIt = (e: MouseEvent): void => {
    if (!opensHere(e) || e.altKey) return;
    if (!ended) chooseView(id, "conversation");
    // With the keyboard too: the message field is what was asked for.
    if (byTouch(e)) dropFocusIntent();
    else askFocus(id, pressOf(e));
  };

  return (
    <article className="kb-compare__col" data-testid="compare-column" data-compare-column={id} data-state={sid === undefined ? "none" : a.state} aria-labelledby={headId} inert={p.away} onFocus={() => p.onHere(id)} onPointerDown={() => p.onHere(id)}>
      <header className="kb-compare__head">
        <h2 className="kb-compare__name" id={headId} dir="auto" title={full}>
          {full}
        </h2>
        {row !== null ? (
          <p className="kb-compare__facts" data-testid="compare-facts">
            {row.term.harness !== "" ? <span>{row.term.harness}</span> : null}
            {model !== null ? <span className="kb-compare__model">{model}</span> : null}
            <RunBadge run={row.run} since={row.activity.since} now={now} />
          </p>
        ) : null}
      </header>
      <div className="kb-compare__body" data-compare-body={id} tabIndex={0} role="group" aria-label={`Answer of ${full}`} aria-busy={a.state === "loading" && sid !== undefined} onScroll={(e) => p.onScrolled(e.currentTarget)}>
        {sent !== undefined && sent.kind !== "sent" ? <Note id="compare-sent">{resultNote(sent)}</Note> : null}
        {row === null ? <Note id="compare-gone">This terminal is gone. It was removed from the list.</Note> : null}
        {ended && row !== null ? <Note id="compare-ended">{whyOver(row, now)}</Note> : null}
        {row?.run === "needs" ? <Asks row={row} /> : null}
        {body}
      </div>
      <div className="kb-compare__acts">
        <button
          type="button"
          className="kb-compare__btn"
          data-testid="compare-copy"
          aria-label={`Copy the answer of ${full}`}
          aria-disabled={off || undefined}
          title={off ? offTitle : "Copy the answer as Markdown"}
          onClick={() => {
            if (text === null || off) return;
            void copyTextOk(text).then((ok) => {
              if (ok) toast.ok("Answer copied");
            });
          }}
        >
          <Icon.Copy aria-hidden="true" />
          Copy
        </button>
        <button
          type="button"
          className="kb-compare__btn"
          data-testid="compare-save"
          aria-label={`Save to kb, the answer of ${full}`}
          aria-disabled={off || undefined}
          title={off ? offTitle : "Make a note of this answer"}
          onClick={() => {
            if (text !== null && !off) setSaving({ text, turnId: a.turn?.id ?? null, ts: a.turn?.ts ?? null });
          }}
        >
          <Icon.Note aria-hidden="true" />
          Save to kb
        </button>
        {row === null ? null : (
          <Link className="kb-compare__btn kb-compare__btn--go" data-testid="compare-go" to={buildHubUrl({ id })} state={FROM_HUB_STATE} aria-label={ended ? `Open the terminal, ${full}` : `Go on here, ${full}`} title={ended ? "Open its page" : "Open the conversation and write the next message"} onClick={openIt}>
            {ended ? "Open the terminal" : "Go on here"}
          </Link>
        )}
      </div>
      {saving !== null && sid !== undefined ? (
        <SaveAnswerSheet answer={saving} sid={sid} liveName={row?.live?.name ?? row?.live?.title} liveProject={row?.live?.project} phone={phone} onClose={() => setSaving(null)} />
      ) : null}
    </article>
  );
});
