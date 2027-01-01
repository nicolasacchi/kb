// NOW2 — "Notes for all agents": what the operator wants every agent of the project to know. A note is a `warn` on the
// project's board in his name; agents have it at their start and at their next message. It is information, never an
// order and never a permission, and it stands until he removes it. A removed one keeps its place, struck through, with
// Undo, until the tab is left.

import { useCallback, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { SlateBoardResponse } from "../../../api/slateTypes";
import { useSlateWrite } from "../../../hooks/useSlates";
import { useDraft, useSending } from "../../drafts";
import { LINE_MAX, NOTES_MAX, isHisNote, nextNotes, noteAge, notesOf, oneLine, type NoteRow } from "./boardLine";
import { hisPost, useAtWork, whyNot } from "./boardPost";

export interface NotesProps {
  termId: string;
  slug: string;
  /** Undefined where nothing was ever posted: the first note makes the board. */
  board: SlateBoardResponse | undefined;
  readUnix: number;
  nowUnix: number;
}

const FULL = `${NOTES_MAX} notes. Remove one to add another.`;

/** One board's notes; the host gives it the board's name as its key. */
export function Notes({ termId, slug, board, readUnix, nowUnix }: NotesProps): ReactElement {
  const post = useSlateWrite();
  const notes = useMemo(() => notesOf(board), [board]);
  const [rows, setRows] = useState<readonly NoteRow[]>([]);
  const [why, setWhy] = useState<{ at: number | "form"; text: string } | null>(null);
  const [said, setSaid] = useState("");
  const [writing, setWriting] = useState(false);
  const [text, setText] = useDraft(termId, `board-note ${slug}`);
  const [sending, setSending] = useSending(termId, `board-note ${slug}`);
  const box = useRef<HTMLElement>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const add = useRef<HTMLButtonElement>(null);
  const { pressing } = useAtWork(box);
  const busy = rows.some((r) => r.busy);
  useLayoutEffect(() => {
    if (!pressing && !busy && !sending) setRows((was) => nextNotes(was, notes));
  }, [notes, pressing, busy, sending]);
  const change = useCallback((key: number, f: (r: NoteRow) => NoteRow) => setRows((was) => was.map((r) => (r.key === key ? f(r) : r))), []);

  // The pressed control is gone: the focus goes to the one in its place.
  const [focus, setFocus] = useState<{ on: number | "field" | "add" } | null>(null);
  useLayoutEffect(() => {
    const now = document.activeElement;
    // He went on elsewhere while it was sent.
    if (focus === null || (now !== document.body && (!box.current?.contains(now) || now instanceof HTMLTextAreaElement))) return;
    const rowOf = (key: number): HTMLElement | null | undefined => box.current?.querySelector<HTMLElement>(`[data-key="${key}"] button:not(:disabled)`);
    const to = focus.on === "field" ? area.current : focus.on === "add" ? add.current : rowOf(focus.on);
    (to ?? box.current?.querySelector<HTMLElement>("button:not(:disabled)"))?.focus();
  }, [focus]);

  const standing = notes.filter(isHisNote).length;
  const full = standing >= NOTES_MAX;

  const save = async (): Promise<void> => {
    const line = oneLine(text);
    if (line === "" || sending || full) return;
    setSending(true);
    setWhy(null);
    const res = await post(slug, hisPost({ kind: "warn", line }));
    setSending(false);
    if (!res.ok) return setWhy({ at: "form", text: whyNot(res) });
    setText((now) => (oneLine(now) === line ? "" : now));
    setWriting(false);
    setSaid("Note saved.");
    setFocus({ on: "add" });
  };
  const remove = async (r: NoteRow): Promise<void> => {
    if (r.busy) return;
    change(r.key, (x) => ({ ...x, busy: true }));
    setWhy(null);
    const res = await post(slug, hisPost({ kind: "drop", line: "Removed", re: r.card.seq }));
    change(r.key, ({ busy: _busy, ...x }) => ({ ...x, removed: res.ok }));
    if (!res.ok) return setWhy({ at: r.key, text: whyNot(res) });
    setSaid("Note removed.");
    setFocus({ on: r.key });
  };
  /** The same text again, as a new post: agents hear it again. */
  const restore = async (r: NoteRow): Promise<void> => {
    if (r.busy || full) return;
    change(r.key, (x) => ({ ...x, busy: true }));
    setWhy(null);
    const { line, body, topic } = r.card;
    const res = await post(slug, hisPost({ kind: "warn", line, ...(body ? { body } : {}), ...(topic ? { topic } : {}) }));
    change(r.key, ({ busy: _busy, ...x }) => (res.ok ? { ...x, removed: false, card: { ...x.card, seq: res.seq, age_secs: 0 } } : x));
    if (!res.ok) return setWhy({ at: r.key, text: whyNot(res) });
    setSaid("The note is back.");
    setFocus({ on: r.key });
  };
  const shut = (): void => {
    setWriting(false);
    setWhy(null);
    setFocus({ on: "add" });
  };
  const keys = (e: KeyboardEvent): void => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
      e.preventDefault();
      void save();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      shut();
    }
  };
  const reason = (at: number | "form"): ReactElement | null =>
    why?.at === at ? (
      <p className="kb-panel__err" role="alert" data-testid="now-note-why">
        {why.text}
      </p>
    ) : null;

  return (
    <section ref={box} className="kb-nowrail__section" data-testid="now-notes" aria-label="Notes for all agents">
      {rows.length > 0 || writing ? <h3 className="kb-panel__title">Notes for all agents</h3> : null}
      {rows.length > 0 ? (
        <ul className="kb-panel__list" role="list">
          {rows.map((r) => {
            const age = noteAge(r.card, readUnix, nowUnix);
            const his = isHisNote(r.card);
            return (
              <li key={r.key} className="kb-nownote" data-testid="now-note" data-key={r.key} data-removed={r.removed ? "1" : undefined}>
                <div className="kb-nownote__main">
                  <p className="kb-nowq2__text" data-testid="now-note-text" dir="auto">
                    {r.card.line}
                  </p>
                  <p className="kb-nowq2__quiet" data-testid="now-note-line">
                    {r.removed ? "Removed" : age.text}
                    {!r.removed && age.old ? <span className="kb-nowq2__quiet--warn">. Still needed?</span> : null}
                    {!r.removed && !his ? ". Written in a terminal in your name" : null}
                  </p>
                  {reason(r.key)}
                </div>
                <div className="kb-nownote__end">
                  {r.removed ? (
                    <button type="button" className="kb-panel__btn" data-testid="now-note-undo" disabled={full || r.busy === true} title={full ? FULL : undefined} onClick={() => void restore(r)}>
                      Undo
                    </button>
                  ) : (
                    <button type="button" className="kb-nownote__bin" data-testid="now-note-remove" aria-label={`Remove note: ${r.card.line}`} title="Remove" disabled={r.busy === true} onClick={() => void remove(r)}>
                      <Icon.Trash aria-hidden="true" />
                    </button>
                  )}
                </div>
              </li>
            );
          })}
        </ul>
      ) : null}
      {writing ? (
        <>
          <textarea
            ref={area}
            className="kb-panel__field kb-nowq2__field"
            data-testid="now-note-field"
            aria-label="Note for all agents"
            placeholder="Do not touch the live shop until Friday."
            rows={2}
            maxLength={LINE_MAX}
            value={text}
            onChange={(e) => setText(e.target.value.replace(/[\r\n]+/g, " "))}
            onKeyDown={keys}
          />
          {reason("form")}
          <div className="kb-nowq2__act">
            <button type="button" className="kb-panel__btn kb-panel__btn--main" data-testid="now-note-save" disabled={sending || full || oneLine(text) === ""} onClick={() => void save()}>
              Save note
            </button>
            <button type="button" className="kb-panel__btn" data-testid="now-note-cancel" onClick={shut}>
              Cancel
            </button>
          </div>
          <p className="kb-panel__hint">Agents of {slug} read it at their next message. It does not stop one that is working.</p>
        </>
      ) : full ? (
        <p className="kb-panel__hint" data-testid="now-note-full">
          {FULL}
        </p>
      ) : (
        <button
          ref={add}
          type="button"
          className="kb-panel__btn kb-nownote__add"
          data-testid="now-note-add"
          onClick={() => {
            setWriting(true);
            setFocus({ on: "field" });
          }}
        >
          {text === "" ? "+ Note for all agents" : "Unfinished note"}
        </button>
      )}
      <p className="kb-nowq2__said-aloud" role="status">
        {said}
      </p>
    </section>
  );
}
