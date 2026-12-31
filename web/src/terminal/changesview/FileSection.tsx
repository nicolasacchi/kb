// One file of the long list: its head, which stays in sight while its lines go by, its changed lines, and the
// comments where they stand. The text is asked for when the file comes near the screen, never before; until then
// the section keeps about the room it will need.
//
// Lines are chosen on their numbers: a click for one, a drag or Shift and the arrows for several. The numbers of a
// file are one stop for Tab, with the arrows inside.

import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type PointerEvent, type ReactElement, type RefObject } from "react";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import { DriveError } from "../phone/driveError";
import type { ChangesBase, DiffState } from "../rail/changes/diffApi";
import { DiffLine } from "../rail/changes/DiffLine";
import { classifyDiff, errorWords, numberRows, stateWords, withoutHeader } from "../rail/changes/diffModel";
import { useFileDiff } from "../rail/changes/useFileDiff";
import { anchorOf, locate, shownNumber, type Anchor } from "./anchor";
import { BASE_WORDS, STATUS_WORDS } from "./changesApi";
import { CommentCard } from "./CommentCard";
import { moveComment, type ReviewComment } from "./reviewStore";

/** So many lines are drawn at first; a longer diff has a button for the rest. */
export const LINES_SHOWN = 500;
/** The height of a line before there is one to measure, and the most room that is kept for lines not loaded yet. */
const LINE_PX = 18;
const ROOM_MAX_PX = 1_200;

export const LOST_WORDS = "The line has changed. This is how it was:";

export interface FileSectionProps {
  termId: string;
  base: ChangesBase;
  /** The copy that is shown; null is the terminal's own folder. */
  copy: string | null;
  file: TermChangedFile;
  comments: readonly ReviewComment[];
  /** The comment whose field is open, when it is one of these. */
  editing: string | null;
  seen: boolean;
  onSeen: (file: TermChangedFile, on: boolean) => void;
  onBegin: (path: string, at: Anchor | null) => void;
  onEdit: (id: string | null) => void;
  onDelete: (c: ReviewComment) => void;
  /** The section has another height now. */
  onSized: () => void;
}

/** The counts of a file in words for a screen reader, and as signs. */
export function countWords(f: Pick<TermChangedFile, "added" | "removed" | "count">): string {
  if (f.count !== undefined) return f.count === 1 ? "1 file" : `${f.count} files`;
  return [...(f.added === null ? [] : [`${f.added} added`]), ...(f.removed === null ? [] : [`${f.removed} removed`])].join(", ");
}

export function Counts({ f }: { f: TermChangedFile }): ReactElement | null {
  if (f.count !== undefined) return f.count === 0 ? null : <span className="kb-chgv__counts">{countWords(f)}</span>;
  if (f.added === null && f.removed === null) return null;
  return (
    <span className="kb-chgv__counts" title={countWords(f)}>
      {f.added === null ? null : <span className="kb-chgv__plus">+{f.added}</span>} {f.removed === null ? null : <span className="kb-chgv__minus">-{f.removed}</span>}
    </span>
  );
}

/** Once: the section is within a screen of the visible part. At once where a browser cannot say. */
function useNear(box: RefObject<HTMLElement | null>): boolean {
  const [near, setNear] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = box.current;
    if (el === null || near) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) setNear(true);
      },
      // The box that scrolls is the root: a margin counts only there.
      { root: el.closest("[data-chg-scroll]"), rootMargin: "100% 0px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [box, near]);
  return near;
}

function folderWords(f: TermChangedFile): string {
  return f.count === 0
    ? "A new folder that is a git repository of its own. Its files are not listed here."
    : `A new folder with ${countWords(f)}, too many to show one by one. Add it to git, or to .gitignore, to change that.`;
}

/** The lines marked for a comment, both ends included, in either order. */
interface Marked {
  a: number;
  b: number;
}

/** The answers that say what the lines of the file are now. */
const TELLS: Readonly<Partial<Record<DiffState, true>>> = { diff: true, clean: true, binary: true, "path-not-found": true };

const lineOf = (t: EventTarget | null): number | null => {
  const v = t instanceof Element ? t.closest<HTMLElement>("[data-line]")?.dataset.line : undefined;
  return v === undefined ? null : Number(v);
};

export const FileSection = memo(function FileSection(p: FileSectionProps): ReactElement {
  const { termId, base, copy, file, comments, editing, seen, onSeen, onBegin, onEdit, onDelete, onSized } = p;
  const root = useRef<HTMLElement>(null);
  const near = useNear(root);
  // A file that was seen is folded; the reader can open it all the same.
  const [open, setOpen] = useState<boolean | null>(null);
  useEffect(() => setOpen(null), [seen]);
  const shown = open ?? !seen;
  const folder = file.count !== undefined;
  const ask = near && shown && !folder && !file.binary;
  const q = useFileDiff(termId, file.path, ask, { base, stamp: file.stamp, ...(copy === null ? {} : { copy }) });
  const text = q.data?.state === "diff" ? (q.data.diff ?? "") : null;
  const rows = useMemo(() => (text === null ? [] : withoutHeader(numberRows(classifyDiff(text)))), [text]);
  const hasLines = rows.some((r) => r.kind === "hunk");

  // Where each comment stands now. Only its own list can say that its line is gone.
  const places = useMemo(() => comments.map((c) => ({ c, place: c.at === null || !hasLines ? null : locate(rows, c.at) })), [comments, rows, hasLines]);
  const known = folder || file.binary || (q.data !== undefined && !q.isPlaceholderData && TELLS[q.data.state] === true);
  useEffect(() => {
    if (!known) return;
    for (const { c, place } of places) if (c.at !== null && (place !== null || c.base === base)) moveComment(termId, c.id, place);
  }, [known, places, base, termId]);

  const [all, setAll] = useState(false);
  const last = places.reduce((n, x) => Math.max(n, x.place?.last ?? 0), 0);
  const cut = !all && rows.length > LINES_SHOWN && last < LINES_SHOWN;
  const lines = cut ? rows.slice(0, LINES_SHOWN) : rows;
  const under = new Map<number, ReviewComment[]>();
  const above: { c: ReviewComment; lost?: string }[] = [];
  for (const { c, place } of places) {
    if (place !== null) under.set(place.last, [...(under.get(place.last) ?? []), c]);
    else if (c.at === null || !known) above.push({ c });
    else above.push({ c, lost: c.base === base ? LOST_WORDS : `Written in "${BASE_WORDS[c.base]}":` });
  }

  const [pick, setPick] = useState<Marked | null>(null);
  const drag = useRef<number | null>(null);
  /** The press that is ending has begun its comment: the click that follows it begins no second one. */
  const begun = useRef(false);
  const firstNo = lines.findIndex((r) => shownNumber(r) !== null);
  const [stopAt, setStopAt] = useState<number | null>(null);
  const stop = stopAt !== null && stopAt < lines.length ? stopAt : firstNo;
  const begin = (a: number, b: number): void => {
    setPick(null);
    const at = anchorOf(rows, a, b);
    if (at !== null) onBegin(file.path, at);
  };

  const box = useRef<HTMLDivElement>(null);
  const numberAt = (i: number): HTMLElement | null => box.current?.querySelector<HTMLElement>(`[data-line="${i}"]`) ?? null;
  // The field closed and left nothing behind that could take the keyboard: it goes to the line.
  const wasEditing = useRef(false);
  useEffect(() => {
    if (editing === null && wasEditing.current && document.activeElement === document.body) numberAt(stop)?.focus({ preventScroll: true });
    wasEditing.current = editing !== null;
  });

  const onPointerDown = (e: PointerEvent): void => {
    begun.current = false;
    // A finger scrolls; its tap is the click.
    if (e.pointerType === "touch" || e.button !== 0) return;
    const at = lineOf(e.target);
    if (at === null) return;
    // With Shift the range goes on from the line that was chosen last.
    const from = e.shiftKey ? stop : at;
    drag.current = from;
    setPick({ a: from, b: at });
  };
  const onPointerMove = (e: PointerEvent): void => {
    if (drag.current === null) return;
    if (e.buttons === 0) {
      drag.current = null;
      return setPick(null);
    }
    // Anywhere on a line counts, not only its number.
    const el = e.target instanceof Element ? e.target.closest(".kb-chgdiff__line") : null;
    const at = lineOf(el?.querySelector("[data-line]") ?? null);
    if (at !== null && at !== pick?.b) setPick({ a: drag.current, b: at });
  };
  const onPointerUp = (e: PointerEvent): void => {
    const from = drag.current;
    drag.current = null;
    if (from === null || pick === null || pick.a === pick.b) return;
    e.preventDefault();
    begun.current = true;
    begin(pick.a, pick.b);
  };
  const onKey = (e: KeyboardEvent): void => {
    const at = lineOf(e.target);
    if (at === null || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === "Escape" && pick !== null) {
      e.preventDefault();
      e.stopPropagation();
      return setPick(null);
    }
    const step = e.key === "ArrowDown" ? 1 : e.key === "ArrowUp" ? -1 : 0;
    if (step === 0) return;
    e.preventDefault();
    let to = at + step;
    while (to >= 0 && to < lines.length && shownNumber(lines[to]) === null) to += step;
    if (to < 0 || to >= lines.length) return;
    setPick(e.shiftKey ? { a: pick?.a ?? at, b: to } : null);
    numberAt(to)?.focus();
  };

  const kind = q.data?.state;
  let body: ReactElement;
  if (folder) body = <p className="kb-chgv__quiet">{folderWords(file)}</p>;
  else if (file.binary) body = <p className="kb-chgv__quiet">A binary file. There is no text to show.</p>;
  else if (q.isError && q.data === undefined) {
    const w = errorWords(q.error instanceof DriveError ? q.error.status : 0, q.error instanceof Error ? q.error.message : "The request failed.", copy ?? undefined);
    body = <StateCard kind={w.kind} size="inline" headingLevel={4} title={w.title} reason={w.reason} actions={[{ label: "Retry", key: "retry", onClick: () => void q.refetch() }]} />;
  } else if (kind === undefined) {
    const room = Math.min(ROOM_MAX_PX, ((file.added ?? 0) + (file.removed ?? 0) + 8) * LINE_PX);
    body = (
      <p className="kb-chgv__quiet" style={{ minHeight: room }} data-testid="review-file-loading">
        Loading
      </p>
    );
  } else if (kind !== "diff") {
    const w = kind === "clean" ? { kind: "empty" as const, title: "Not changed any more", reason: "Refresh the list to take it out." } : stateWords(kind, q.data?.bytes ?? 0);
    body = <StateCard kind={w.kind} size="inline" headingLevel={4} title={w.title} reason={w.reason} />;
  } else if (!hasLines) {
    body = <p className="kb-chgv__quiet">{rows.some((r) => r.text.startsWith("old mode")) ? "Only the mode of the file changed." : "The file is empty."}</p>;
  } else {
    const from = pick === null ? -1 : Math.min(pick.a, pick.b);
    const to = pick === null ? -1 : Math.max(pick.a, pick.b);
    const changed = (i: number): boolean => lines[i]?.kind === "add" || lines[i]?.kind === "del";
    body = (
      <>
        <div
          ref={box}
          className="kb-chgdiff__lines kb-chgv__lines"
          data-testid="review-lines"
          role="group"
          aria-label={`Changed lines of ${file.path}`}
          data-marking={pick === null ? undefined : ""}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onKeyDown={onKey}
          onFocus={(e) => {
            const at = lineOf(e.target);
            if (at !== null) setStopAt(at);
          }}
          onClick={(e) => {
            const at = lineOf(e.target);
            const done = begun.current;
            begun.current = false;
            if (at === null || done) return;
            if (pick !== null && pick.a !== pick.b) begin(pick.a, pick.b);
            else begin(at, at);
          }}
        >
          {lines.flatMap((r, i) => {
            const here = under.get(i);
            return [
              <DiffLine
                key={i}
                kind={r.kind}
                text={r.text}
                at={i}
                no={shownNumber(r)}
                stop={i === stop}
                picked={i >= from && i <= to}
                first={changed(i) && !changed(i - 1)}
              />,
              ...(here ?? []).map((c) => (
                <CommentCard key={c.id} termId={termId} c={c} editing={editing === c.id} onEdit={onEdit} onDelete={onDelete} />
              )),
            ];
          })}
        </div>
        {cut ? (
          <button type="button" className="kb-chgv__btn" data-testid="review-lines-all" onClick={() => setAll(true)}>
            Show all {rows.length} lines
          </button>
        ) : null}
      </>
    );
  }

  const sizeKey = `${shown} ${kind ?? ""} ${rows.length} ${q.isError}`;
  useLayoutEffect(() => onSized(), [sizeKey, onSized]);

  const slash = file.path.lastIndexOf("/", file.path.length - 2) + 1;
  const n = comments.length;
  return (
    <section ref={root} className="kb-chgv__file" data-testid="review-file" data-path={file.path} data-seen={seen ? "" : undefined}>
      <header className="kb-chgv__filehead">
        <button
          type="button"
          className="kb-chgv__fold"
          data-testid="review-file-fold"
          aria-expanded={shown}
          aria-label={`Lines of ${file.path}`}
          onClick={() => setOpen(!shown)}
        >
          <Icon.Chevron aria-hidden="true" className={shown ? "kb-chgv__chev kb-chgv__chev--open" : "kb-chgv__chev"} />
        </button>
        <h3 className="kb-chgv__path" tabIndex={-1} data-chg-head="" data-chg-stop={seen || (shown && hasLines) ? undefined : ""} title={file.path}>
          <span className="kb-chgv__dir">{file.path.slice(0, slash)}</span>
          <span className="kb-chgv__base">{file.path.slice(slash)}</span>
        </h3>
        <span className="kb-chgv__status" data-status={file.status}>
          {STATUS_WORDS[file.status]}
        </span>
        <Counts f={file} />
        {n > 0 ? (
          <span className="kb-chgv__status" data-testid="review-file-comments">
            {n === 1 ? "1 comment" : `${n} comments`}
          </span>
        ) : null}
        <span className="kb-chgv__fileacts">
          <button type="button" className="kb-chgv__btn" data-testid="review-file-comment" onClick={() => onBegin(file.path, null)}>
            Comment on file
          </button>
          <label className="kb-chgv__seen">
            <input type="checkbox" data-testid="review-seen" checked={seen} aria-label={`Seen: ${file.path}`} onChange={(e) => onSeen(file, e.target.checked)} />
            Seen
          </label>
        </span>
      </header>
      {q.isError && q.data !== undefined ? (
        <p className="kb-chgv__quiet" role="status">
          This file could not be read again. These are its lines from before.
        </p>
      ) : null}
      {above.map(({ c, lost }) => (
        <CommentCard key={c.id} termId={termId} c={c} editing={editing === c.id} onEdit={onEdit} onDelete={onDelete} lost={lost} />
      ))}
      {shown ? body : null}
      {!shown
        ? places.flatMap(({ c, place }) =>
            place === null ? [] : [<CommentCard key={c.id} termId={termId} c={c} editing={editing === c.id} onEdit={onEdit} onDelete={onDelete} />],
          )
        : null}
    </section>
  );
});
