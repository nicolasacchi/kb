// NOW2 — the questions that wait for the operator, at the top of the Now tab and only while there is one. A question is
// answered in the terminal of the agent that asked; one whose agent has no terminal here stands with its name. The
// answer goes to the board and to the number he SAW, never to a newer one he did not read. A row keeps its place and
// its height until the tab is left; what he wrote is never thrown away. Posts are data: every line is a text node.

import { useCallback, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Link } from "react-router-dom";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { SlateBoardCard } from "../../../api/slateTypes";
import type { TermRow } from "../../../api/terms";
import { useSlateWrite } from "../../../hooks/useSlates";
import { agoText } from "../../../lib/guestBoard";
import { draftOf, endDraft, moveDraft, setSending, useDraft, useSending } from "../../drafts";
import {
  LINE_MAX,
  NOT_NEEDED_LINE,
  YES_LINE,
  asksHere,
  describeAsker,
  nextRows,
  noEarlier,
  oneLine,
  suggests,
  versionOf,
  type AskRow,
} from "./boardLine";
import { hisPost, useAtWork, whyNot } from "./boardPost";

const answerField = (slug: string, seq: number): string => `board-answer ${slug}#${seq}`;

const sameRows = (a: readonly AskRow[], b: readonly AskRow[]): boolean =>
  a.length === b.length && a.every((r, i) => sameRow(r, b[i]));

function sameRow(a: AskRow, b: AskRow): boolean {
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]) as Set<keyof AskRow>;
  return [...keys].every((k) => a[k] === b[k]);
}

/** The quiet line of a row: who asked, when, and what became of it. */
function quiet(r: AskRow, readUnix: number, nowUnix: number): { text: string; warn: boolean } {
  if (r.sent) return { text: r.ended || r.sent.kind === "done" ? "Kept on the board." : "Read at your next message, or sooner.", warn: false };
  if (r.closed) return { text: "This question is closed.", warn: true };
  if (r.changed) return { text: "The question has changed. Read it again.", warn: true };
  if (r.back !== undefined) return { text: r.back, warn: false };
  const who = r.from === null ? (r.ended ? "The agent may have ended. " : "") : `From ${r.from}${r.ended ? ", may have ended" : ""}. `;
  const said = r.card.last_answer ? ` An agent answered: ${r.card.last_answer.line}` : "";
  return { text: `${who}Asked ${agoText(readUnix - r.card.age_secs, noEarlier(readUnix, nowUnix) * 1000)}.${said}`, warn: false };
}

interface RowProps {
  row: AskRow;
  slug: string;
  termId: string;
  readUnix: number;
  nowUnix: number;
  writing: boolean;
  why: string | undefined;
  onWrite: (open: boolean) => void;
  onAnswer: (line: string) => void;
  onClose: () => void;
  onUndo: () => void;
}

function QuestionRow({ row: r, slug, termId, readUnix, nowUnix, writing, why, onWrite, onAnswer, onClose, onUndo }: RowProps): ReactElement {
  const field = answerField(slug, r.card.seq);
  const [text, setText] = useDraft(termId, field);
  const [sending] = useSending(termId, field);
  const box = useRef<HTMLLIElement>(null);
  // Sent, the row stays as high as it was.
  const [high, setHigh] = useState(0);
  const area = useRef<HTMLTextAreaElement>(null);
  const undo = useRef<HTMLButtonElement>(null);
  const write = useRef<HTMLButtonElement>(null);
  // The control that was pressed is gone: the focus goes to the one in its place, if it was here.
  const shown = r.sent ? "sent" : writing ? "field" : "buttons";
  const was = useRef(shown);
  useLayoutEffect(() => {
    if (was.current === shown) return;
    was.current = shown;
    if (document.activeElement !== document.body && !box.current?.contains(document.activeElement)) return;
    (shown === "sent" ? undo : shown === "field" ? area : write).current?.focus();
  }, [shown]);
  const off = r.busy === true || sending;
  const line = quiet(r, readUnix, nowUnix);
  // Two things to say do not fit in one line of the panel. The room for them stays whatever the line says later.
  const two = r.ended || r.card.last_answer !== undefined;
  const send = (answer: string): void => {
    if (answer === "" || off || r.closed) return;
    setHigh(box.current?.offsetHeight ?? 0);
    onAnswer(answer);
  };
  const keys = (e: KeyboardEvent): void => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      send(oneLine(text));
    } else if (e.key === "Escape") {
      // Only the field: the panels under it stay open.
      e.preventDefault();
      e.stopPropagation();
      onWrite(false);
    }
  };
  // An answer of another agent, or the rest of the question, is on the board's page.
  const more = r.card.body !== null || r.card.last_answer !== undefined;
  return (
    <li
      ref={box}
      className="kb-nowq2__row"
      data-testid="now-q"
      data-seq={r.card.seq}
      data-state={r.sent ? "sent" : r.closed ? "closed" : "open"}
      style={r.sent && high > 0 ? { minHeight: high } : undefined}
    >
      <p className="kb-nowq2__text" data-testid="now-q-text" dir="auto">
        {r.card.line}
      </p>
      <div className="kb-nowq2__line">
        <span className={`kb-nowq2__quiet${line.warn ? " kb-nowq2__quiet--warn" : ""}${two ? " kb-nowq2__quiet--two" : ""}`} data-testid="now-q-line" title={line.text}>
          {line.text}
        </span>
        {more ? (
          <Link className="kb-nowq2__more" data-testid="now-q-more" to={`/slates/${encodeURIComponent(slug)}?post=${r.card.seq}`}>
            Read more
          </Link>
        ) : null}
      </div>
      {r.sent ? (
        <div className="kb-nowq2__act">
          <span className="kb-nowq2__said" data-testid="now-q-said" title={r.sent.line}>
            {r.sent.kind === "done" ? "Question closed" : `You answered: ${r.sent.line}`}
          </span>
          <button ref={undo} type="button" className="kb-panel__btn" data-testid="now-q-undo" disabled={off} onClick={onUndo}>
            Undo
          </button>
        </div>
      ) : writing ? (
        <>
          <textarea
            ref={area}
            className="kb-panel__field kb-nowq2__field"
            data-testid="now-q-field"
            aria-label="Your answer"
            rows={2}
            maxLength={LINE_MAX}
            value={text}
            onChange={(e) => setText(e.target.value.replace(/[\r\n]+/g, " "))}
            onKeyDown={keys}
          />
          <div className="kb-nowq2__act">
            <button type="button" className="kb-panel__btn kb-panel__btn--main" data-testid="now-q-send" disabled={off || r.closed === true || oneLine(text) === ""} onClick={() => send(oneLine(text))}>
              Send answer
            </button>
            <button type="button" className="kb-panel__btn" data-testid="now-q-cancel" onClick={() => onWrite(false)}>
              Cancel
            </button>
          </div>
        </>
      ) : (
        <div className="kb-nowq2__act">
          {suggests(r.card.line) ? (
            <button type="button" className="kb-panel__btn kb-panel__btn--main" data-testid="now-q-yes" title={`Sends: ${YES_LINE}`} disabled={off || r.closed === true} onClick={() => send(YES_LINE)}>
              Yes, do that
            </button>
          ) : null}
          <button ref={write} type="button" className="kb-panel__btn" data-testid="now-q-write" disabled={r.closed === true && text === ""} onClick={() => onWrite(true)}>
            {text === "" ? "Write an answer" : "Unfinished answer"}
          </button>
          {r.ended ? (
            <button
              type="button"
              className="kb-panel__btn"
              data-testid="now-q-close"
              disabled={off || r.closed === true}
              onClick={() => {
                setHigh(box.current?.offsetHeight ?? 0);
                onClose();
              }}
            >
              Close question
            </button>
          ) : null}
        </div>
      )}
      {why !== undefined ? (
        <p className="kb-panel__err" role="alert" data-testid="now-q-why">
          {why}
        </p>
      ) : null}
    </li>
  );
}

export interface QuestionsProps {
  termId: string;
  slug: string;
  waits: readonly SlateBoardCard[];
  readUnix: number;
  nowUnix: number;
  /** This terminal's verified session. */
  sid: string | undefined;
  /** The sessions with a row in "Also on this project". */
  elsewhere: ReadonlySet<string>;
  terms: readonly TermRow[];
  termsOk: boolean;
  live: readonly LiveStatusRow[];
}

/** One board's questions; the host gives it the board's name as its key. */
export function Questions({ termId, slug, waits, readUnix, nowUnix, sid, elsewhere, terms, termsOk, live }: QuestionsProps): ReactElement {
  const post = useSlateWrite();
  const [rows, setRows] = useState<readonly AskRow[]>([]);
  const latest = useRef(rows);
  const put = useCallback((next: readonly AskRow[]) => {
    if (sameRows(latest.current, next)) return;
    latest.current = next;
    setRows(next);
  }, []);
  const change = useCallback((key: number, f: (r: AskRow) => AskRow) => put(latest.current.map((r) => (r.key === key ? f(r) : r))), [put]);
  const [why, setWhy] = useState<Readonly<Record<number, string>>>({});
  const [open, setOpen] = useDraft(termId, "board-ask");
  const openNow = useRef(open);
  openNow.current = open;
  const [said, setSaid] = useState("");
  const box = useRef<HTMLElement>(null);
  const at = useAtWork(box);
  const about = useMemo(() => ({ sid, terms, termsOk, live }), [sid, terms, termsOk, live]);
  const busy = rows.some((r) => r.busy);
  const here = useMemo(() => asksHere({ ...about, waits, elsewhere }), [about, waits, elsewhere]);
  const name = (seq: number): string => `${slug}#${seq}`;

  // What the board says now, taken in before it is drawn. While he writes or presses, new rows wait.
  useLayoutEffect(() => {
    if (at.pressing) return;
    const begun = (seq: number): boolean => openNow.current === `${slug}#${seq}` || draftOf(termId, answerField(slug, seq)) !== "";
    const before = latest.current;
    const place = !at.writing && !before.some((r) => r.busy);
    const next = nextRows(before, here, waits, (c) => describeAsker(c, about), begun, place);
    // An edit gave a question another number: what he wrote for it goes along.
    const moved = (from: number, to: number): void => {
      moveDraft(termId, answerField(slug, from), answerField(slug, to));
      if (openNow.current === `${slug}#${from}`) setOpen(`${slug}#${to}`);
    };
    const marked = next.map((r) => {
      const old = before.find((b) => b.key === r.key);
      if (old !== undefined) {
        if (old.card.seq !== r.card.seq) moved(old.card.seq, r.card.seq);
        return r;
      }
      // Edited while the tab was away.
      const was = r.card.was ?? r.card.supersedes;
      if (was === undefined || !begun(was)) return r;
      moved(was, r.card.seq);
      return { ...r, changed: true as const };
    });
    put(marked);
  }, [here, waits, about, at.pressing, at.writing, busy, slug, termId, put, setOpen]);

  const waitsNow = useRef(waits);
  waitsNow.current = waits;
  /** The question is still the one he reads. When it is not, the row says so and nothing is sent. */
  const asSeen = (r: AskRow): boolean => {
    const now = versionOf(r.card, waitsNow.current);
    if (now === undefined) {
      change(r.key, (x) => ({ ...x, closed: true }));
      return false;
    }
    if (now.seq === r.card.seq && !r.changed) return true;
    if (now.seq === r.card.seq) {
      // The first press after a change only says that he read it.
      change(r.key, ({ changed: _changed, ...x }) => ({ ...x, back: "Press again to send your answer." }));
      setSaid("Press again to send your answer.");
      return false;
    }
    // It changed under his finger: this press said nothing, the next one answers the new text.
    moveDraft(termId, answerField(slug, r.card.seq), answerField(slug, now.seq));
    if (openNow.current === name(r.card.seq)) setOpen(name(now.seq));
    change(r.key, (x) => ({ ...x, card: now, back: "The question has changed. Read it again." }));
    setSaid("The question has changed. Read it again.");
    return false;
  };

  const send = async (r: AskRow, kind: "answer" | "done", line: string): Promise<void> => {
    if (r.busy || !asSeen(r)) return;
    const field = answerField(slug, r.card.seq);
    change(r.key, (x) => ({ ...x, busy: true }));
    setSending(termId, field, true);
    setWhy(({ [r.key]: _old, ...rest }) => rest);
    const res = await post(slug, hisPost({ kind, line, re: r.card.seq, ...(kind === "answer" && r.card.topic ? { topic: r.card.topic } : {}) }));
    setSending(termId, field, false);
    if (!res.ok) {
      change(r.key, ({ busy: _busy, ...x }) => x);
      setWhy((w) => ({ ...w, [r.key]: whyNot(res) }));
      return;
    }
    if (kind === "answer") endDraft(termId, field, (text) => oneLine(text) === line);
    if (openNow.current === name(r.card.seq)) setOpen("");
    change(r.key, ({ busy: _busy, back: _back, ...x }) => ({ ...x, sent: { seq: res.seq, line, kind } }));
    setSaid(kind === "done" ? "Question closed." : "Answered.");
  };

  const undo = async (r: AskRow): Promise<void> => {
    if (r.busy || r.sent === undefined) return;
    const { sent } = r;
    change(r.key, (x) => ({ ...x, busy: true }));
    setWhy(({ [r.key]: _old, ...rest }) => rest);
    const res = await post(slug, hisPost({ kind: "drop", line: "Taken back", re: sent.seq }));
    if (!res.ok) {
      change(r.key, ({ busy: _busy, ...x }) => x);
      setWhy((w) => ({ ...w, [r.key]: whyNot(res) }));
      return;
    }
    const back = sent.kind === "done" || r.ended ? "The question is open again." : "Taken back. The agent may have read it already.";
    change(r.key, ({ busy: _busy, sent: _sent, ...x }) => ({ ...x, back }));
    setSaid(back);
  };

  return (
    <section ref={box} className={rows.length > 0 ? "kb-nowrail__section" : "kb-nowq2__none"} data-testid="now-questions" aria-label={rows.length > 0 ? "Questions for you" : undefined}>
      {rows.length > 0 ? (
        <>
          <h3 className="kb-panel__title">{rows.length === 1 ? "Question for you" : "Questions for you"}</h3>
          <ul className="kb-panel__list" role="list">
            {rows.map((r) => (
              <QuestionRow
                key={r.key}
                row={r}
                slug={slug}
                termId={termId}
                readUnix={readUnix}
                nowUnix={nowUnix}
                writing={open === name(r.card.seq) && r.sent === undefined}
                why={why[r.key]}
                onWrite={(on) => {
                  setOpen(on ? name(r.card.seq) : "");
                  change(r.key, ({ back: _back, ...x }) => x);
                }}
                onAnswer={(line) => void send(r, "answer", line)}
                onClose={() => void send(r, "done", NOT_NEEDED_LINE)}
                onUndo={() => void undo(r)}
              />
            ))}
          </ul>
        </>
      ) : null}
      <p className="kb-nowq2__said-aloud" role="status">
        {said}
      </p>
    </section>
  );
}
