// One Tab stop for a long list of session rows, with Up, Down, Home and End
// moving between them, and j and k from anywhere on the page. Without it, Tab
// walks every row before it reaches what comes after the list. The rows are
// found in the DOM, so groups and headings in between need no numbering of
// their own. A key moves the focus and nothing else: Enter opens the row, as
// it does any link.

import { useCallback, useEffect, useState, type FocusEvent, type KeyboardEvent } from "react";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { isEditableTarget } from "../lib/keymap";

/** A dialog on top has the keyboard. */
const LAYER = 'dialog[open], [role="dialog"][aria-modal="true"]';

export interface RowSelectors {
  /** A row: the element that carries `data-session-id`. */
  row: string;
  /** What takes the focus in it. */
  target: string;
}

export type RowRoving = {
  /** The session id of the row that Tab reaches; null for an empty list. */
  stop: string | null;
  /** Spread on the element that holds every row. */
  listProps: {
    onFocus: (e: FocusEvent<HTMLElement>) => void;
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => void;
  };
};

export function useRowRoving(ids: readonly string[], { row: ROW, target: TARGET }: RowSelectors): RowRoving {
  const [focusId, setFocusId] = useState<string | null>(null);

  const onFocus = useCallback(
    (e: FocusEvent<HTMLElement>) => {
      const id = e.target.closest<HTMLElement>(ROW)?.dataset.sessionId;
      if (id) setFocusId(id);
    },
    [ROW],
  );

  const onKeyDown = useCallback(
    (e: KeyboardEvent<HTMLElement>) => {
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
      const target = (e.target as HTMLElement).closest<HTMLElement>(ROW)?.querySelector<HTMLElement>(TARGET);
      if (!target) return;
      const targets = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(TARGET));
      const next = rovingIndex(e.key, targets.indexOf(target), targets.length);
      if (next === null) return;
      e.preventDefault();
      targets[next].focus();
    },
    [ROW, TARGET],
  );

  return { stop: rovingStop(ids, focusId, null), listProps: { onFocus, onKeyDown } };
}

/**
 * `j` and `k`: the next and the row before, over every row on the page; the first one when none has the focus. On
 * the window, so the switch for single keys covers them.
 */
export function useRowLetters({ row: ROW, target: TARGET }: RowSelectors): void {
  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent): void => {
      if (e.key !== "j" && e.key !== "k") return;
      if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey) return;
      if (isEditableTarget(e.target) || document.querySelector(LAYER) !== null) return;
      const targets = Array.from(document.querySelectorAll<HTMLElement>(TARGET));
      const held = document.activeElement?.closest<HTMLElement>(ROW)?.querySelector<HTMLElement>(TARGET);
      const at = held ? targets.indexOf(held) : -1;
      const next = at === -1 ? targets[0] : targets[at + (e.key === "j" ? 1 : -1)];
      if (next === undefined) return;
      e.preventDefault();
      next.focus();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ROW, TARGET]);
}
