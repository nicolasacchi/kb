// PHONEMIN — the phone's find bar: query, match note, Prev, Next, Close, above the Drive dock.
//
// Reuses the desktop Find's search (`../find.ts`) over the terminal's own buffer and marks the
// current match with `term.select`. It never writes a byte to the socket and never touches the
// grid size. Focus: opening focuses the field (the direct-typing proxy blurs, accepted); closing
// returns focus to the proxy only when `restoreFocus` says it is on, else leaves focus alone.
// Close = the Close button, Escape in the field, or the platform close request (no history entry).

import { useEffect, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { beforeMoved, findNext, FIND_START, type FindHit, type FindLineSource } from "../find";
import { useWholeHistory, type HistoryState } from "../shortHistory";
import { findNote } from "./phoneFind";

/** The slice of the xterm Terminal the bar uses (a fake in the dom test). */
export interface FindTerm {
  readonly rows: number;
  readonly buffer: {
    readonly active: {
      readonly type?: string;
      readonly length: number;
      readonly baseY: number;
      readonly viewportY: number;
      getLine(y: number): { translateToString(trimRight?: boolean): string } | undefined;
    };
  };
  scrollLines(n: number): void;
  select?(column: number, row: number, length: number): void;
  clearSelection?(): void;
}

export interface PhoneFindBarProps {
  term: FindTerm;
  /** How much of the history the terminal holds (default: all of it). */
  history?: HistoryState;
  /** The history is short: fetch the rest. */
  onNeedHistory?: () => void;
  onClose: () => void;
  /** Called when the bar closes: refocus the direct-typing proxy (the caller knows whether it is on). */
  restoreFocus?: () => void;
}

function sourceOf(term: FindTerm): FindLineSource {
  const buf = term.buffer.active;
  return { length: buf.length, lineToString: (y) => buf.getLine(y)?.translateToString(true) ?? "" };
}

export function PhoneFindBar({ term, history = "whole", onNeedHistory, onClose, restoreFocus }: PhoneFindBarProps): ReactElement {
  const [query, setQuery] = useState("");
  const [note, setNote] = useState("");
  const input = useRef<HTMLInputElement | null>(null);
  const hit = useRef<FindHit>(FIND_START);
  const termRef = useRef(term);
  termRef.current = term;
  const root = useRef<HTMLDivElement | null>(null);
  // Over a full-screen program its screen is all there is to search.
  const covered = (): HistoryState => (termRef.current.buffer.active.type === "alternate" ? "whole" : history);
  const askForRest = (): void => {
    if (covered() === "short") onNeedHistory?.();
  };

  // A match selection must not outlive the bar's own focus: once focus lands anywhere else (the
  // terminal, the direct-typing proxy) a Ctrl/Cmd+C would copy the match instead of sending ^C.
  useEffect(() => {
    const onFocusIn = (e: FocusEvent): void => {
      const el = root.current;
      if (el === null || (e.target instanceof Node && el.contains(e.target))) return;
      try {
        termRef.current.clearSelection?.();
      } catch {
        // a disposed terminal has no selection left to clear
      }
    };
    document.addEventListener("focusin", onFocusIn);
    return () => document.removeEventListener("focusin", onFocusIn);
  }, []);

  useEffect(() => {
    input.current?.focus();
    // Any unmount (Read mode, a different term, Close) must not leave a stale selection behind:
    // the direct-typing proxy's Ctrl/Cmd+C reads `hasSelection` and would copy instead of sending ^C.
    return () => {
      try {
        termRef.current.clearSelection?.();
      } catch {
        // a disposed terminal has no selection left to clear
      }
    };
  }, []);

  const close = (): void => {
    try {
      termRef.current.clearSelection?.();
    } catch {
      // a disposed terminal has no selection left to clear
    }
    onClose();
    restoreFocus?.();
  };
  // Android Back / Escape anywhere closes the bar first (no history entry, a no-op without CloseWatcher).
  useCloseRequest(true, close);

  const reveal = (h: FindHit): void => {
    const t = termRef.current;
    const buf = t.buffer.active;
    // Keep the match on screen: scroll only when it is outside the visible rows, centred.
    if (h.line < buf.viewportY || h.line >= buf.viewportY + t.rows) {
      const target = Math.min(Math.max(h.line - Math.floor(t.rows / 2), 0), buf.baseY);
      t.scrollLines(target - buf.viewportY);
    }
    t.select?.(h.col, h.line, h.length);
  };

  const step = (dir: 1 | -1): void => {
    const t = termRef.current;
    if (query === "") {
      setNote("");
      return;
    }
    askForRest();
    const src = sourceOf(t);
    const next = findNext(src, query, hit.current, dir);
    if (!next) {
      setNote(findNote(src, query, null, covered()));
      return;
    }
    hit.current = next;
    reveal(next);
    setNote(findNote(src, query, next, covered()));
  };

  // The older lines of a short history are fetched as soon as the bar is open. Until they are there the
  // note says what was searched; then it counts again, and a match it stood on is found again.
  const count = (value: string): void => setNote(findNote(sourceOf(termRef.current), value, null, covered()));
  useWholeHistory(history, true, {
    need: () => {
      count(query);
      askForRest();
    },
    rows: () => {
      count(query);
      return termRef.current.buffer.active.length;
    },
    arrived: (added) => {
      if (hit.current.length === 0) return count(query);
      hit.current = beforeMoved(hit.current, added);
      step(1);
    },
  });

  const onChange = (value: string): void => {
    setQuery(value);
    hit.current = FIND_START;
    termRef.current.clearSelection?.();
    askForRest();
    count(value);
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
    <div ref={root} className="kb-term-phone__find" role="search" aria-label="Find in terminal" data-testid="kb-term-phone-findbar">
      <input
        ref={input}
        type="text"
        className="kb-term-phone__find-input"
        data-testid="kb-term-phone-find-input"
        aria-label="Find in terminal"
        placeholder="Find"
        value={query}
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        enterKeyHint="search"
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={onKeyDown}
      />
      <span className="kb-term-phone__find-note" data-short={note !== "" && covered() !== "whole" ? "" : undefined} role="status" aria-live="polite" data-testid="kb-term-phone-find-note">
        {note}
      </span>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-phone-find-prev" aria-label="Previous match" onClick={() => step(-1)}>
        Prev
      </button>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-phone-find-next" aria-label="Next match" onClick={() => step(1)}>
        Next
      </button>
      <button type="button" className="kb-term-phone__btn" data-testid="kb-term-phone-find-close" aria-label="Close find" onClick={close}>
        Close
      </button>
    </div>
  );
}
