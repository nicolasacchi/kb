// One Tab stop for a long list of session rows, with Up, Down, Home and End
// moving between them. Without it, Tab walks every row before it reaches what
// comes after the list. The rows are found in the DOM, so day groups and
// threads in between need no numbering of their own.

import { useCallback, useState, type FocusEvent, type KeyboardEvent } from "react";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";

const ROW = "[data-session-id]";
const ROW_BUTTON = ".kb-ses__row-btn";

export type RowRoving = {
  /** The session id of the row that Tab reaches; null for an empty list. */
  stop: string | null;
  /** Spread on the element that holds every row. */
  listProps: {
    onFocus: (e: FocusEvent<HTMLElement>) => void;
    onKeyDown: (e: KeyboardEvent<HTMLElement>) => void;
  };
};

export function useRowRoving(ids: readonly string[], selectedId: string | null): RowRoving {
  const [focusId, setFocusId] = useState<string | null>(null);

  const onFocus = useCallback((e: FocusEvent<HTMLElement>) => {
    const id = e.target.closest<HTMLElement>(ROW)?.dataset.sessionId;
    if (id) setFocusId(id);
  }, []);

  const onKeyDown = useCallback((e: KeyboardEvent<HTMLElement>) => {
    if (e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const row = (e.target as HTMLElement).closest<HTMLElement>(ROW);
    const button = row?.querySelector<HTMLElement>(ROW_BUTTON);
    if (!button) return;
    const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(ROW_BUTTON));
    const next = rovingIndex(e.key, buttons.indexOf(button), buttons.length);
    if (next === null) return;
    e.preventDefault();
    buttons[next].focus();
  }, []);

  return { stop: rovingStop(ids, focusId, selectedId), listProps: { onFocus, onKeyDown } };
}
