// CONVPAGE — the scrolling list of the Conversation rail. Text nodes only.
//
// ONE scroller (`conv-scroll`) for both modes so its scrollTop survives the
// switch: at or below WINDOW_THRESHOLD rows the list is plain; above it the
// rows are windowed with the repo's virtualiser (@tanstack/react-virtual, the
// VirtualList pattern), keyed by turn id so a prepend keeps every measured
// size. A prepend keeps the row the operator was looking at where it was: the
// first visible row id + its offset are recorded on scroll and restored after
// the rows change (windowed: virtual coordinates first, then a few animation
// frames of DOM drift correction).
//
// Rows are memoised: a row re-renders for its own data, its match mark and the
// shared bookmark/note/resend state, never for the rail's freshness tick or a
// find keystroke that leaves its mark alone. The scroll anchor is measured at
// most once per animation frame; a row change flushes a measurement still
// pending before React writes the new rows, so a prepend always restores the
// row that was at the top when it landed.
//
// The rows come in the order they are drawn. With the newest on top
// (`newestFirst`) a new turn lands ABOVE what is read, and so does the answer of
// the turn before: every row change then keeps the row that is read where it was,
// except for a reader who is at the top, who sees the new turn.

import {
  Component,
  forwardRef,
  memo,
  useEffect,
  useImperativeHandle,
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactElement,
  type ReactNode,
  type Ref,
} from "react";
import { useVirtualizer, type VirtualizerOptions } from "@tanstack/react-virtual";
import type { ConvRow } from "../../api/generated/ConvRow";
import { Icon } from "@kb/ui/icons";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";
import { toast } from "../../lib/toast";
import { tryWriteClipboardText } from "../clipboard";
import { useDraft } from "../drafts";
import { ResendActions } from "./resend/ResendActions";
import type { ResendApi } from "./resend/useResend";
import { WINDOW_THRESHOLD } from "./convPages";
import { isTurnId } from "./convBookmarks";
import { MAX_NOTES_PER_SESSION, MAX_NOTE_CHARS, type NoteResult } from "./convNotes";
import { copyText, excerpt } from "./conversationRows";
import { LARGE_ANSWER_CHARS, type CopyAnswer } from "./convAnswer";

export const ANSWER_NOT_CAPTURED = "Full answer not captured yet. Copy excerpt copies what the rail shows.";

export type MatchMark = "current" | "match" | undefined;

export interface ConvListHandle {
  /** Scroll the row into the middle of the scroller; false when the id is not in the list. */
  scrollToId: (id: string, align?: "center" | "nearest") => boolean;
  scrollEdge: (edge: "top" | "bottom") => void;
  /** Scroll to (windowed: mount) the row, then focus it. */
  focusRow: (id: string) => void;
  captureAnchor: () => void;
}

/** CONV2: the browser-local bookmark toggle of a row; null hides the star (presumed binding, no sid). */
export interface RowBookmarks {
  has: (turnId: string) => boolean;
  /** The bookmark the next/previous stepper last landed on (marks the row, never persisted). */
  cursor: string | null;
  toggle: (turnId: string) => void;
}

/** CONV3: the browser-local note of a row; null hides the note control (presumed binding, no sid). */
export interface RowNotes {
  get: (turnId: string) => string | undefined;
  save: (turnId: string, text: string) => NoteResult;
  remove: (turnId: string) => void;
}

export const NOTE_CAP_MESSAGE = `Note limit reached (${MAX_NOTES_PER_SESSION})`;
const NOTE_TOO_LONG_MESSAGE = `A note is at most ${MAX_NOTE_CHARS} characters`;

export type VirtualOverrides = Partial<VirtualizerOptions<HTMLDivElement, HTMLElement>>;

interface Props {
  /** Whose panel it is: an unsaved note is kept for this terminal (`drafts.ts`). */
  termId: string;
  rows: readonly ConvRow[];
  hrefFor: (row: ConvRow) => string | null;
  resend: ResendApi;
  mine: boolean;
  matches: ReadonlySet<string>;
  current: string | null;
  /** The turn that asks what the agent asks now: only that one is marked "Pending". */
  pendingId?: string | null;
  bookmarks?: RowBookmarks | null;
  notes?: RowNotes | null;
  /** CONVCOPY: fetches one turn's full answer on click; absent hides "Copy answer". */
  copyAnswer?: CopyAnswer;
  /** A line of text before the row `id` ("New since you looked"); with the newest on top it stands after it. */
  line?: { id: string; text: string } | null;
  /** The newest turn is the first row. */
  newestFirst?: boolean;
  /** The control that loads older turns: it stands at the end where they come. */
  older?: ReactNode;
  /** Test seam only (jsdom measures zero): merged over the virtualiser options. */
  virtualOptions?: VirtualOverrides;
}

const ESTIMATE_ROW_PX = 140;
const OVERSCAN = 6;
/** Scrolled less than this is at the top. */
const AT_TOP_PX = 8;

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? "" : "s"}`;
}

interface RowProps {
  termId: string;
  row: ConvRow;
  href: string | null;
  resend: ResendApi;
  mine: boolean;
  mark: MatchMark;
  asking: boolean;
  bookmarks?: RowBookmarks | null;
  notes?: RowNotes | null;
  copyAnswer?: CopyAnswer;
  /** The line that stands before this row, or after it (`lineAfter`). */
  line?: string;
  lineAfter?: boolean;
  windowedIndex?: number;
  /** Windowed only: the row's offset in the list (px). A number, so an unmoved row keeps equal props. */
  start?: number;
  measureRef?: Ref<HTMLLIElement>;
}

const Row = memo(function Row({ termId, row, href, resend, mine, mark, asking, bookmarks, notes, copyAnswer, line, lineAfter = false, windowedIndex, start, measureRef }: RowProps): ReactElement {
  const phone = resend.phone;
  const lp = useLongPressLabel();
  const starred = bookmarks ? bookmarks.has(row.id) : false;
  const noteOn = !!notes && isTurnId(row.id);
  const note = noteOn ? notes?.get(row.id) : undefined;
  const [draft, setDraft] = useDraft(termId, `note ${row.id}`);
  // "opened" by the reader just now takes the focus; "back" is an editor that came back with its text and does not.
  const [editor, setEditor] = useState<"opened" | "back" | null>(draft === "" ? null : "back");
  const editing = editor !== null;
  const [noteErr, setNoteErr] = useState<string | null>(null);
  const closeEditor = (): void => {
    setEditor(null);
    setDraft("");
  };
  const openEditor = (): void => {
    if (editing) {
      closeEditor();
      return;
    }
    setDraft(note ?? "");
    setNoteErr(null);
    setEditor("opened");
  };
  const saveNote = (): void => {
    if (!notes) return;
    const r = notes.save(row.id, draft);
    if (r === "capped") setNoteErr(NOTE_CAP_MESSAGE);
    else if (r === "too-long") setNoteErr(NOTE_TOO_LONG_MESSAGE);
    else if (r === "invalid") setNoteErr("This turn cannot carry a note");
    else closeEditor();
  };
  const onNoteKey = (e: KeyboardEvent<HTMLTextAreaElement>): void => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      closeEditor();
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      saveNote();
    }
  };
  const [copying, setCopying] = useState(false);
  const [answerNote, setAnswerNote] = useState<string | null>(null);
  const copyingRef = useRef(false);
  const onCopyAnswer = async (): Promise<void> => {
    if (!copyAnswer || copyingRef.current) return;
    copyingRef.current = true;
    setCopying(true);
    setAnswerNote(null);
    try {
      const r = await copyAnswer(row);
      if (r.kind === "none") {
        setAnswerNote(ANSWER_NOT_CAPTURED);
        toast.info(ANSWER_NOT_CAPTURED);
      } else if (!(await tryWriteClipboardText(r.text))) {
        toast.err("Could not copy to the clipboard");
      } else {
        toast.ok(r.text.length > LARGE_ANSWER_CHARS ? `Copied answer (${Math.ceil(r.text.length / 1024)} KB)` : "Copied answer");
      }
    } catch {
      toast.err("Could not load the full answer");
    } finally {
      copyingRef.current = false;
      setCopying(false);
    }
  };
  const onCopy = async (): Promise<void> => {
    if (!(await tryWriteClipboardText(copyText(row)))) toast.err("Could not copy to the clipboard");
  };
  const lineEl =
    line === undefined ? null : (
      <p className={lineAfter ? "kb-convrail__since kb-convrail__since--after" : "kb-convrail__since"} data-testid="conv-since">
        {line}
      </p>
    );
  return (
    <li
      className={windowedIndex === undefined ? "kb-convrail__row" : "kb-convrail__row kb-convrail__row--win"}
      data-testid="conv-row"
      data-turn={row.id}
      data-match={mark}
      data-bm-cursor={bookmarks && bookmarks.cursor === row.id ? "true" : undefined}
      data-index={windowedIndex}
      data-phone={phone ? "" : undefined}
      style={start === undefined ? undefined : { transform: `translateY(${start}px)` }}
      ref={measureRef}
    >
      {lineAfter ? null : lineEl}
      <div className="kb-convrail__card">
        {phone ? (
          // PHUICONV: ONE row of 44 px verbs: open, copy, star, Paste prompt (text, it writes to the
          // terminal) and More. The set is fixed, not width-dependent.
          <div className="kb-convrail__actions" data-testid="conv-actions">
            {href ? (
              <a
                className="kb-convrail__btn kb-convrail__iconbtn"
                data-testid="conv-jump"
                href={href}
                target="_blank"
                rel="noreferrer"
                aria-label={`Open turn ${row.n} in the session reader`}
                {...lp.bind}
              >
                <Icon.OpenInReader width={18} height={18} aria-hidden="true" focusable={false} />
              </a>
            ) : null}
            <button
              type="button"
              className="kb-convrail__btn kb-convrail__iconbtn"
              data-testid="conv-copy"
              aria-label={`Copy excerpt of turn ${row.n} (prompt and answer as shown)`}
              onClick={() => void onCopy()}
              {...lp.bind}
            >
              <Icon.Copy width={18} height={18} aria-hidden="true" focusable={false} />
            </button>
            {bookmarks && isTurnId(row.id) ? (
              <button
                type="button"
                className="kb-convrail__btn kb-convrail__iconbtn kb-convrail__star"
                data-testid="conv-bookmark"
                aria-pressed={starred}
                aria-label={starred ? `Remove bookmark from turn ${row.n}` : `Bookmark turn ${row.n}`}
                title={starred ? "Remove bookmark (kept in this browser only)" : "Bookmark this turn (kept in this browser only)"}
                onClick={() => bookmarks.toggle(row.id)}
                {...lp.bind}
              >
                <Icon.Star width={18} height={18} aria-hidden="true" focusable={false} />
              </button>
            ) : null}
            <ResendActions
              row={row}
              resend={resend}
              moreExtra={
                <>
                  {copyAnswer && row.answer !== null ? (
                    <button
                      type="button"
                      className="kb-convrail__btn kb-convrail__morerow"
                      data-testid="conv-copy-answer"
                      aria-label={`Copy full answer of turn ${row.n}`}
                      aria-disabled={copying}
                      aria-busy={copying}
                      onClick={() => void onCopyAnswer()}
                    >
                      <Icon.Copy width={16} height={16} aria-hidden="true" focusable={false} />
                      {copying ? "Copying..." : "Copy answer"}
                    </button>
                  ) : null}
                  {noteOn ? (
                    <button
                      type="button"
                      className="kb-convrail__btn kb-convrail__morerow kb-convrail__notebtn"
                      data-testid="conv-note-toggle"
                      aria-pressed={note !== undefined}
                      aria-expanded={editing}
                      aria-label={note !== undefined ? `Edit note on turn ${row.n}` : `Add note to turn ${row.n}`}
                      title={note !== undefined ? "Edit note (kept in this browser only)" : "Add a note (kept in this browser only)"}
                      onClick={openEditor}
                    >
                      <Icon.Note width={16} height={16} aria-hidden="true" focusable={false} />
                      {note !== undefined ? "Edit note" : "Add note"}
                    </button>
                  ) : null}
                </>
              }
            />
            <LongPressLabelView label={lp.label} />
          </div>
        ) : (
          <div className="kb-convrail__head">
            <span className="kb-convrail__n">#{row.n}</span>
            <span className="kb-convrail__tools">
              {bookmarks && isTurnId(row.id) ? (
                <button
                  type="button"
                  className="kb-convrail__btn kb-convrail__iconbtn kb-convrail__star"
                  data-testid="conv-bookmark"
                  aria-pressed={starred}
                  aria-label={starred ? `Remove bookmark from turn ${row.n}` : `Bookmark turn ${row.n}`}
                  title={starred ? "Remove bookmark (kept in this browser only)" : "Bookmark this turn (kept in this browser only)"}
                  onClick={() => bookmarks.toggle(row.id)}
                >
                  <Icon.Star />
                </button>
              ) : null}
              {noteOn ? (
                <button
                  type="button"
                  className="kb-convrail__btn kb-convrail__iconbtn kb-convrail__notebtn"
                  data-testid="conv-note-toggle"
                  aria-pressed={note !== undefined}
                  aria-expanded={editing}
                  aria-label={note !== undefined ? `Edit note on turn ${row.n}` : `Add note to turn ${row.n}`}
                  title={note !== undefined ? "Edit note (kept in this browser only)" : "Add a note (kept in this browser only)"}
                  onClick={openEditor}
                >
                  <Icon.Note />
                </button>
              ) : null}
              {href ? (
                <a
                  className="kb-convrail__btn"
                  data-testid="conv-jump"
                  href={href}
                  target="_blank"
                  rel="noreferrer"
                  aria-label={`Open turn ${row.n} in the session reader`}
                >
                  Open turn
                </a>
              ) : null}
              <button
                type="button"
                className="kb-convrail__btn"
                data-testid="conv-copy"
                aria-label={`Copy excerpt of turn ${row.n} (prompt and answer as shown)`}
                onClick={() => void onCopy()}
              >
                Copy excerpt
              </button>
              {copyAnswer && row.answer !== null ? (
                <button
                  type="button"
                  className="kb-convrail__btn"
                  data-testid="conv-copy-answer"
                  aria-label={`Copy full answer of turn ${row.n}`}
                  aria-disabled={copying}
                  aria-busy={copying}
                  onClick={() => void onCopyAnswer()}
                >
                  {copying ? "Copying..." : "Copy answer"}
                </button>
              ) : null}
            </span>
          </div>
        )}
        {answerNote ? (
          <p className="kb-convrail__hint" data-testid="conv-copy-answer-note" role="status">
            {answerNote}
          </p>
        ) : null}
        {phone ? null : <ResendActions row={row} resend={resend} />}
        <p className="kb-convrail__prompt">
          {phone ? <span className="kb-convrail__n">#{row.n} </span> : null}
          {row.prompt}
        </p>
        {mine ? null : row.answer === null ? (
          <p className="kb-convrail__answer kb-convrail__answer--none">No answer yet</p>
        ) : (
          <p className="kb-convrail__answer">{excerpt(row.answer)}</p>
        )}
        {row.asks.length > 0 ? (
          <ul className="kb-convrail__asks" role="list">
            {row.asks.map((a, i) => (
              <li key={i} className="kb-convrail__ask" data-testid="conv-ask" data-kind={a.kind}>
                <span className="kb-convrail__q">{a.q}</span>
                {a.options.length > 0 ? <span className="kb-convrail__opts">{a.options.join(" · ")}</span> : null}
                {a.pending && asking ? (
                  <span className="kb-convrail__chip kb-convrail__chip--pending" data-pending="true">
                    Pending
                  </span>
                ) : a.answer !== null ? (
                  <span className="kb-convrail__chip">{a.answer}</span>
                ) : null}
              </li>
            ))}
          </ul>
        ) : null}
        {noteOn && editing ? (
          <div className="kb-convrail__noteedit" data-testid="conv-note-editor">
            <textarea
              className="kb-convrail__input kb-convrail__noteinput"
              data-testid="conv-note-input"
              aria-label={`Note for turn ${row.n}`}
              maxLength={MAX_NOTE_CHARS}
              rows={3}
              value={draft}
              autoFocus={editor === "opened"}
              onChange={(e) => {
                setDraft(e.target.value);
                setNoteErr(null);
              }}
              onKeyDown={onNoteKey}
            />
            <div className="kb-convrail__noteactions">
              <span className="kb-convrail__hint" data-testid="conv-note-count">{`${draft.length}/${MAX_NOTE_CHARS}`}</span>
              <button type="button" className="kb-convrail__btn" data-testid="conv-note-save" onClick={saveNote}>
                Save
              </button>
              {note !== undefined ? (
                <button
                  type="button"
                  className="kb-convrail__btn"
                  data-testid="conv-note-delete"
                  onClick={() => {
                    notes?.remove(row.id);
                    closeEditor();
                  }}
                >
                  Delete
                </button>
              ) : null}
              <button type="button" className="kb-convrail__btn" data-testid="conv-note-cancel" onClick={closeEditor}>
                Cancel
              </button>
            </div>
            {noteErr ? (
              <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-note-error" role="alert">
                {noteErr}
              </p>
            ) : null}
          </div>
        ) : note !== undefined ? (
          <p className="kb-convrail__note" data-testid="conv-note-text">
            {note}
          </p>
        ) : null}
        <div className="kb-convrail__meta">
          {row.commits.map((c) => (
            <span key={c} className="kb-convrail__chip kb-convrail__chip--sha" data-testid="conv-commit">
              {c.slice(0, 7)}
            </span>
          ))}
          {row.files_touched > 0 ? <span className="kb-convrail__count">{plural(row.files_touched, "file")}</span> : null}
          {row.errors > 0 ? <span className="kb-convrail__count">{plural(row.errors, "error")}</span> : null}
          {row.subagents.n > 0 ? <span className="kb-convrail__count">{plural(row.subagents.n, "subagent")}</span> : null}
        </div>
      </div>
      {lineAfter ? lineEl : null}
    </li>
  );
});

interface WindowedHandle {
  scrollToIndex: (index: number, align: "start" | "center" | "end" | "auto") => void;
  startOf: (index: number) => number | null;
}

interface WindowedProps extends Omit<Props, "virtualOptions" | "older"> {
  scrollerRef: { current: HTMLDivElement | null };
  overrides?: VirtualOverrides;
  markOf: (id: string) => MatchMark;
}

const WindowedBody = forwardRef<WindowedHandle, WindowedProps>(function WindowedBody(
  { termId, rows, hrefFor, resend, mine, scrollerRef, overrides, markOf, pendingId, bookmarks, notes, copyAnswer, line, newestFirst },
  handleRef,
) {
  const virt = useVirtualizer<HTMLDivElement, HTMLLIElement>({
    count: rows.length,
    getScrollElement: () => scrollerRef.current,
    estimateSize: () => ESTIMATE_ROW_PX,
    overscan: OVERSCAN,
    getItemKey: (i) => rows[i]?.id ?? i,
    ...(overrides as Partial<VirtualizerOptions<HTMLDivElement, HTMLLIElement>> | undefined),
  });
  useImperativeHandle(
    handleRef,
    () => ({
      scrollToIndex: (index, align) => virt.scrollToIndex(index, { align }),
      // `measurementsCache` is refreshed by every render's getTotalSize()/getVirtualItems().
      startOf: (index) => (virt as unknown as { measurementsCache?: { start: number }[] }).measurementsCache?.[index]?.start ?? null,
    }),
    [virt],
  );
  return (
    <ul
      className="kb-convrail__list kb-convrail__list--win"
      role="list"
      style={{ height: `${virt.getTotalSize()}px` }}
    >
      {virt.getVirtualItems().map((v) => {
        const r = rows[v.index];
        if (!r) return null;
        return (
          <Row
            key={r.id}
            termId={termId}
            row={r}
            href={hrefFor(r)}
            resend={resend}
            mine={mine}
            mark={markOf(r.id)}
            asking={r.id === pendingId}
            bookmarks={bookmarks}
            notes={notes}
            copyAnswer={copyAnswer}
            line={line?.id === r.id ? line.text : undefined}
            lineAfter={newestFirst}
            windowedIndex={v.index}
            start={v.start}
            measureRef={virt.measureElement}
          />
        );
      })}
    </ul>
  );
});

interface Anchor {
  id: string;
  offset: number;
}

interface BeforeRowsCommitProps {
  rows: readonly ConvRow[];
  /** The row the line stands before. */
  lineAt: string | null;
  flush: () => void;
}

/**
 * Runs `flush` when the rows or the line's place changed, BEFORE React writes that change into the
 * DOM: the one moment the old rows are still laid out and the new ones are
 * known to be coming. Hooks have no such phase; `getSnapshotBeforeUpdate` is it.
 */
class BeforeRowsCommit extends Component<BeforeRowsCommitProps> {
  getSnapshotBeforeUpdate(prev: Readonly<BeforeRowsCommitProps>): null {
    if (prev.rows !== this.props.rows || prev.lineAt !== this.props.lineAt) this.props.flush();
    return null;
  }

  componentDidUpdate(): void {
    // Declared because React requires it beside getSnapshotBeforeUpdate.
  }

  render(): null {
    return null;
  }
}

const ConversationListImpl = forwardRef<ConvListHandle, Props>(function ConversationList(
  { termId, rows, hrefFor, resend, mine, matches, current, pendingId, bookmarks, notes, copyAnswer, line, newestFirst = false, older, virtualOptions },
  handleRef,
) {
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  // The scroller is the PARENT of the windowed body, so its ref attaches after
  // the body's layout effects: the virtualiser would mount without a scroll
  // element. Holding the element in state renders the body once it exists.
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const setScrollerRef = useCallback((el: HTMLDivElement | null): void => {
    scrollerRef.current = el;
    setScroller(el);
  }, []);
  const winRef = useRef<WindowedHandle | null>(null);
  const anchorRef = useRef<Anchor | null>(null);
  const settlingRef = useRef(false);
  const settleGenRef = useRef(0);
  const prevFirstRef = useRef<string | null>(null);
  const lineAt = line?.id ?? null;
  const prevLineRef = useRef({ rows, lineAt });
  const prevOrderRef = useRef(newestFirst);
  /** The reader was at the top when the rows last changed, and is not writing in one of them. */
  const atTopRef = useRef(true);
  /** The animation frame a scroll scheduled its anchor measurement on; 0 = none pending. */
  const captureFrameRef = useRef(0);
  const windowed = rows.length > WINDOW_THRESHOLD;

  const markOf = (id: string): MatchMark => (id === current ? "current" : matches.has(id) ? "match" : undefined);

  const rowEls = (): HTMLElement[] =>
    scrollerRef.current ? Array.from(scrollerRef.current.querySelectorAll<HTMLElement>('[data-testid="conv-row"]')) : [];
  const rowEl = (id: string): HTMLElement | null => rowEls().find((e) => e.dataset.turn === id) ?? null;

  const captureAnchor = (): void => {
    // Measuring now answers a measurement still scheduled.
    if (captureFrameRef.current !== 0) {
      cancelAnimationFrame(captureFrameRef.current);
      captureFrameRef.current = 0;
    }
    const sc = scrollerRef.current;
    if (!sc || settlingRef.current) return;
    const top = sc.getBoundingClientRect().top;
    for (const el of rowEls()) {
      const r = el.getBoundingClientRect();
      if (r.bottom > top + 1) {
        anchorRef.current = { id: el.dataset.turn ?? "", offset: r.top - top };
        return;
      }
    }
  };

  // Scroll events arrive several per frame and a measurement reads every mounted row's box:
  // one per frame is all the anchor needs.
  const scheduleCapture = (): void => {
    if (captureFrameRef.current !== 0) return;
    if (typeof requestAnimationFrame !== "function") {
      captureAnchor();
      return;
    }
    captureFrameRef.current = requestAnimationFrame(() => {
      captureFrameRef.current = 0;
      captureAnchor();
    });
  };
  // A scroll whose measurement has not run yet must still count before the rows change under it.
  const flushCapture = (): void => {
    // With the newest on top any change restores the anchor, so it is measured at each: what is above it may have
    // changed its height since the last scroll.
    if (newestFirst || captureFrameRef.current !== 0) captureAnchor();
    const sc = scrollerRef.current;
    const at = document.activeElement;
    const writing = at instanceof HTMLTextAreaElement && sc !== null && sc.contains(at);
    atTopRef.current = sc !== null && sc.scrollTop <= AT_TOP_PX && !writing;
  };
  useEffect(
    () => () => {
      if (captureFrameRef.current !== 0) cancelAnimationFrame(captureFrameRef.current);
    },
    [],
  );

  // An explicit scroll (match, edge, focus) outranks a pending anchor settle.
  const cancelSettle = (): void => {
    settleGenRef.current += 1;
    settlingRef.current = false;
  };

  const restoreAnchor = (): void => {
    const sc = scrollerRef.current;
    const a = anchorRef.current ? { ...anchorRef.current } : null;
    if (!sc || !a || a.id === "") return;
    const idx = rows.findIndex((r) => r.id === a.id);
    if (idx < 0) return;
    if (windowed) {
      const start = winRef.current?.startOf(idx) ?? null;
      const listTop = sc.querySelector<HTMLElement>("ul")?.offsetTop ?? 0;
      if (start !== null) sc.scrollTop = start + listTop - a.offset;
    }
    const drift = (): number => {
      const el = rowEl(a.id);
      if (!el || !sc) return 0;
      return el.getBoundingClientRect().top - sc.getBoundingClientRect().top - a.offset;
    };
    const d0 = drift();
    if (Math.abs(d0) > 0.5) sc.scrollTop += d0;
    // Every row of a plain list is laid out already. Only a windowed one still measures rows; correcting the plain one
    // later would undo what the reader scrolls meanwhile.
    if (!windowed || typeof requestAnimationFrame !== "function") return;
    settlingRef.current = true;
    const gen = settleGenRef.current;
    let frames = 0;
    const settle = (): void => {
      if (gen !== settleGenRef.current) return;
      const d = drift();
      if (Math.abs(d) > 0.5) sc.scrollTop += d;
      frames += 1;
      if (frames < 4) requestAnimationFrame(settle);
      else {
        settlingRef.current = false;
        captureAnchor();
      }
    };
    requestAnimationFrame(settle);
  };

  // After every row change: a prepend restores the recorded anchor, and so does
  // a line that comes, goes or moves among the same rows; anything else just
  // refreshes it. With the newest on top anything can have changed above what is
  // read, so there every change restores it, but not for a reader at the top. The
  // other order starts at its top.
  useLayoutEffect(() => {
    const first = rows.length > 0 ? rows[0].id : null;
    const prevFirst = prevFirstRef.current;
    prevFirstRef.current = first;
    const was = prevLineRef.current;
    prevLineRef.current = { rows, lineAt };
    const turned = prevOrderRef.current !== newestFirst;
    prevOrderRef.current = newestFirst;
    if (turned) {
      cancelSettle();
      if (scrollerRef.current) scrollerRef.current.scrollTop = 0;
      captureAnchor();
      return;
    }
    if (newestFirst) {
      const read = anchorRef.current?.id;
      if (!atTopRef.current && rows.some((r) => r.id === read)) {
        restoreAnchor();
        return;
      }
      cancelSettle();
      captureAnchor();
      return;
    }
    const lineMoved = was.rows === rows && was.lineAt !== lineAt;
    if (lineMoved || (prevFirst !== null && first !== null && prevFirst !== first && rows.some((r, i) => i > 0 && r.id === prevFirst))) {
      restoreAnchor();
      return;
    }
    captureAnchor();
    // restoreAnchor/captureAnchor read refs and `rows` of this very render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rows, lineAt, newestFirst]);

  useImperativeHandle(handleRef, () => ({
    scrollToId: (id, align = "center") => {
      cancelSettle();
      const idx = rows.findIndex((r) => r.id === id);
      if (idx < 0) return false;
      if (windowed) {
        winRef.current?.scrollToIndex(idx, align === "center" ? "center" : "auto");
        return true;
      }
      const sc = scrollerRef.current;
      const el = rowEl(id);
      if (!sc || !el) return false;
      const delta = el.getBoundingClientRect().top - sc.getBoundingClientRect().top;
      const want = align === "center" ? (sc.clientHeight - el.offsetHeight) / 2 : 0;
      sc.scrollTop += delta - want;
      return true;
    },
    scrollEdge: (edge) => {
      cancelSettle();
      const sc = scrollerRef.current;
      if (!sc) return;
      if (edge === "top") {
        sc.scrollTop = 0;
      } else if (windowed) {
        winRef.current?.scrollToIndex(rows.length - 1, "end");
      } else {
        sc.scrollTop = sc.scrollHeight;
      }
    },
    focusRow: (id) => {
      cancelSettle();
      const idx = rows.findIndex((r) => r.id === id);
      if (idx < 0) return;
      const land = (el: HTMLElement): void => {
        el.tabIndex = -1;
        el.scrollIntoView?.({ block: "nearest" });
        el.focus();
      };
      const now = rowEl(id);
      if (now) {
        land(now);
        return;
      }
      if (windowed) winRef.current?.scrollToIndex(idx, "center");
      // The virtualiser mounts the row after the scroll lands: poll a few frames.
      const later = (fn: () => void): void => {
        if (typeof requestAnimationFrame === "function") requestAnimationFrame(fn);
        else setTimeout(fn, 16);
      };
      let frames = 0;
      const poll = (): void => {
        const el = rowEl(id);
        if (el) land(el);
        else if (frames < 60) {
          frames += 1;
          // The library's own scroll did not mount the row yet (or an
          // environment never fires scroll events for a scrollTop write):
          // put the row at the top of the scroller ourselves and say so.
          const sc = scrollerRef.current;
          const start = windowed ? (winRef.current?.startOf(idx) ?? null) : null;
          if (frames === 3 && sc && start !== null) {
            sc.scrollTop = Math.max(0, start - sc.clientHeight / 2);
            sc.dispatchEvent(new Event("scroll"));
          }
          later(poll);
        }
      };
      later(poll);
    },
    captureAnchor,
  }));

  return (
    <div
      className="kb-convrail__scroll"
      data-testid="conv-scroll"
      data-windowed={windowed ? "true" : "false"}
      data-order={newestFirst ? "newest" : "oldest"}
      ref={setScrollerRef}
      onScroll={scheduleCapture}
    >
      <BeforeRowsCommit rows={rows} lineAt={lineAt} flush={flushCapture} />
      {newestFirst ? null : older}
      {windowed ? (
        scroller === null ? null : (
        <WindowedBody
          ref={winRef}
          termId={termId}
          rows={rows}
          hrefFor={hrefFor}
          resend={resend}
          mine={mine}
          matches={matches}
          current={current}
          scrollerRef={scrollerRef}
          overrides={virtualOptions}
          markOf={markOf}
          pendingId={pendingId}
          bookmarks={bookmarks}
          notes={notes}
          copyAnswer={copyAnswer}
          line={line}
          newestFirst={newestFirst}
        />
        )
      ) : (
        <ul className="kb-convrail__list" role="list">
          {rows.map((r) => (
            <Row key={r.id} termId={termId} row={r} href={hrefFor(r)} resend={resend} mine={mine} mark={markOf(r.id)} asking={r.id === pendingId} bookmarks={bookmarks} notes={notes} copyAnswer={copyAnswer} line={line?.id === r.id ? line.text : undefined} lineAfter={newestFirst} />
          ))}
        </ul>
      )}
      {newestFirst ? older : null}
    </div>
  );
});

/** Memoised: the rail re-renders every 30 s for its freshness caption, with nothing here to redraw. */
export const ConversationList = memo(ConversationListImpl);
