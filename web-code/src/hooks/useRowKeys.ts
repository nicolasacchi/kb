import { useCallback, useState, type FocusEvent, type KeyboardEvent } from "react";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";

const ROW = "[data-kbc-rowkey]";

export interface RowKeyProps {
  "data-kbc-rowkey": string;
  tabIndex: 0 | -1;
}

/// A long list as ONE tab stop: Tab enters it at the row used last and leaves
/// it again, the arrows walk the rows, Home and End reach the ends.
///
/// `ids` are the rows as drawn, top to bottom. Spread `listProps` on the
/// element around them and `rowProps(id)` on each row's own link or button.
/// Only a focused ROW answers the keys: a control beside it keeps its own, and
/// a key held with a modifier is left to the command bus. The handler takes
/// the event with `preventDefault`, which is what the bus stands down on.
export function useRowKeys(ids: readonly string[]) {
  const [focusId, setFocusId] = useState<string | null>(null);
  const stop = rovingStop(ids, focusId, null);

  const onFocus = useCallback((e: FocusEvent<HTMLElement>) => {
    const id = (e.target as HTMLElement).getAttribute("data-kbc-rowkey");
    if (id !== null) setFocusId(id);
  }, []);

  const onKeyDown = useCallback((e: KeyboardEvent<HTMLElement>) => {
    if (e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const row = e.target as HTMLElement;
    if (!row.matches(ROW)) return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(ROW));
    const next = rovingIndex(e.key, rows.indexOf(row), rows.length);
    if (next === null) return;
    e.preventDefault();
    rows[next]?.focus();
  }, []);

  return {
    listProps: { onFocus, onKeyDown },
    rowProps: (id: string): RowKeyProps => ({ "data-kbc-rowkey": id, tabIndex: id === stop ? 0 : -1 }),
    /// For a second control inside a row: a tab stop only beside the row's own.
    isStop: (id: string): boolean => id === stop,
  };
}
