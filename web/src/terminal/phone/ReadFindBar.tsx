// PHONEMIN2 - Find inside the phone Read view: query, match note, Prev, Next, Close, above the snapshot.
//
// The Read view is native text (a `<pre>` of the snapshot), so the match is shown with a DOM Selection
// over the pre's text nodes and scrolled into the scroller's visible area. The search is the desktop
// Find's own (`../find.ts`, `findNext`), over the rendered snapshot text split into lines. It never
// writes a byte to the socket, never changes the mode and never touches the grid. Close = the Close
// button, Escape in the field, or the platform close request; closing clears only the Selection this
// bar made (a selection the operator made themselves stays).

import { useEffect, useRef, useState, type KeyboardEvent, type ReactElement, type RefObject } from "react";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { findNext, FIND_START, type FindHit, type FindLineSource } from "../find";
import type { HistoryState } from "../shortHistory";
import { findNote } from "./phoneFind";

/** The placeholder line of a picture (ReadView renders it as `[image]`); never a match. */
const IMAGE_LINE = "[image]";

export interface ReadFindBarProps {
  /** The rendered snapshot text (`pre.textContent`), read at call time. */
  getText: () => string;
  /** Changes when the snapshot is re-taken (Refresh): the count is recomputed, the stale match dropped. */
  rev: unknown;
  /** How much of the history the snapshot holds (default: all of it). */
  history?: HistoryState;
  scroller: RefObject<HTMLElement | null>;
  pre: RefObject<HTMLElement | null>;
  onClose: () => void;
}

interface Lines {
  src: FindLineSource;
  /** Offset of each line's first character in the pre's text. */
  starts: number[];
}

function linesOf(text: string): Lines {
  const raw = text.split("\n");
  const starts: number[] = [];
  let at = 0;
  for (const l of raw) {
    starts.push(at);
    at += l.length + 1;
  }
  return { src: { length: raw.length, lineToString: (y) => (raw[y] === IMAGE_LINE ? "" : (raw[y] ?? "")) }, starts };
}

/** A Range over text offsets [start, end) of `root`'s text nodes (spans and anchors crossed), or null. */
function rangeAt(root: HTMLElement, start: number, end: number): Range | null {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let pos = 0;
  let started = false;
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const len = (n.nodeValue ?? "").length;
    if (!started && start < pos + len) {
      range.setStart(n, start - pos);
      started = true;
    }
    if (started && end <= pos + len) {
      range.setEnd(n, end - pos);
      return range;
    }
    pos += len;
  }
  return null;
}

/** Scroll the scroller so `range` is visible; centred only when it is outside the visible area. */
function reveal(scroller: HTMLElement, range: Range): void {
  if (typeof range.getBoundingClientRect !== "function") return;
  const r = range.getBoundingClientRect();
  const s = scroller.getBoundingClientRect();
  if (r.top >= s.top && r.bottom <= s.bottom) return;
  scroller.scrollTop += r.top - s.top - (s.height - r.height) / 2;
}

export function ReadFindBar({ getText, rev, history = "whole", scroller, pre, onClose }: ReadFindBarProps): ReactElement {
  const [query, setQuery] = useState("");
  const [note, setNote] = useState("");
  const input = useRef<HTMLInputElement | null>(null);
  const hit = useRef<FindHit>(FIND_START);
  const made = useRef<Range | null>(null);

  /** Drop the selection this bar made (and only that one). */
  const clearMine = (): void => {
    const mine = made.current;
    made.current = null;
    if (!mine) return;
    const sel = document.getSelection();
    if (!sel || sel.rangeCount === 0) return;
    const cur = sel.getRangeAt(0);
    const same =
      cur.startContainer === mine.startContainer &&
      cur.startOffset === mine.startOffset &&
      cur.endContainer === mine.endContainer &&
      cur.endOffset === mine.endOffset;
    if (same) sel.removeAllRanges();
  };

  useEffect(() => {
    input.current?.focus();
    return () => clearMine();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Refresh re-takes the snapshot: the old match is gone, the count follows the new text.
  useEffect(() => {
    hit.current = FIND_START;
    made.current = null;
    setNote(findNote(linesOf(getText()).src, query, null, history));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rev, history]);

  const close = (): void => {
    clearMine();
    onClose();
  };
  useCloseRequest(true, close);

  const step = (dir: 1 | -1): void => {
    if (query === "") {
      setNote("");
      return;
    }
    const { src, starts } = linesOf(getText());
    const next = findNext(src, query, hit.current, dir);
    if (!next) {
      setNote(findNote(src, query, null, history));
      return;
    }
    hit.current = next;
    setNote(findNote(src, query, next, history));
    const root = pre.current;
    const at = starts[next.line];
    if (!root || at === undefined) return;
    const range = rangeAt(root, at + next.col, at + next.col + next.length);
    if (!range) return;
    const sel = document.getSelection();
    sel?.removeAllRanges();
    sel?.addRange(range);
    made.current = range;
    const sc = scroller.current;
    if (sc) reveal(sc, range);
  };

  const onChange = (value: string): void => {
    setQuery(value);
    hit.current = FIND_START;
    clearMine();
    setNote(findNote(linesOf(getText()).src, value, null, history));
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    } else if (e.key === "Enter") {
      e.preventDefault();
      step(e.shiftKey ? -1 : 1);
    }
  };

  return (
    <div className="kb-term-phone__find kb-term-read__find" role="search" aria-label="Find in snapshot" data-testid="kb-term-read-findbar">
      <input
        ref={input}
        type="text"
        className="kb-term-phone__find-input"
        data-testid="kb-term-read-find-input"
        aria-label="Find in snapshot"
        placeholder="Find"
        value={query}
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        enterKeyHint="search"
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={onKeyDown}
      />
      <span className="kb-term-phone__find-note" data-short={note !== "" && history !== "whole" ? "" : undefined} role="status" aria-live="polite" data-testid="kb-term-read-find-note">
        {note}
      </span>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-read-find-prev" aria-label="Previous match" onClick={() => step(-1)}>
        Prev
      </button>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-read-find-next" aria-label="Next match" onClick={() => step(1)}>
        Next
      </button>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-read-find-close" aria-label="Close find" onClick={close}>
        Close
      </button>
    </div>
  );
}
