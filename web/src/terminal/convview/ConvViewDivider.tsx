// CVVIEW - the 8 px draggable edge between the Conversation view and the live
// strip. Pointer capture while dragging, Up/Down one row, Home/End min/max.
// The value is the STRIP height in rows: dragging up grows it.

import { useRef, type KeyboardEvent, type PointerEvent, type ReactElement } from "react";
import { keepFocus } from "./ConvText";
import { MIN_STRIP_ROWS } from "./stripRows";

/** Rows after a drag of `dy` CSS px (positive = down = a smaller strip), clamped. */
export function dragStripRows(startRows: number, dy: number, cellPx: number, min: number, max: number): number {
  if (!(cellPx > 0)) return startRows;
  const next = Math.round(startRows - dy / cellPx);
  return Math.min(max, Math.max(min, next));
}

export function ConvViewDivider(props: {
  stripRows: number;
  cellPx: number;
  min?: number;
  max: number;
  onChange(rows: number): void;
}): ReactElement {
  const { stripRows, cellPx, max, onChange } = props;
  const min = props.min ?? MIN_STRIP_ROWS;
  const drag = useRef<{ y: number; rows: number } | null>(null);
  const lo = Math.min(min, max);

  const onPointerDown = (e: PointerEvent<HTMLDivElement>): void => {
    e.preventDefault();
    drag.current = { y: e.clientY, rows: stripRows };
    e.currentTarget.setPointerCapture?.(e.pointerId);
  };
  const onPointerMove = (e: PointerEvent<HTMLDivElement>): void => {
    const d = drag.current;
    if (!d) return;
    const next = dragStripRows(d.rows, e.clientY - d.y, cellPx, lo, max);
    if (next !== stripRows) onChange(next);
  };
  const end = (e: PointerEvent<HTMLDivElement>): void => {
    drag.current = null;
    e.currentTarget.releasePointerCapture?.(e.pointerId);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    let next: number | null = null;
    if (e.key === "ArrowUp") next = stripRows + 1;
    else if (e.key === "ArrowDown") next = stripRows - 1;
    else if (e.key === "Home") next = lo;
    else if (e.key === "End") next = max;
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    const clamped = Math.min(max, Math.max(lo, next));
    if (clamped !== stripRows) onChange(clamped);
  };

  return (
    <div
      className="kb-convview__divider"
      role="separator"
      aria-orientation="horizontal"
      aria-label="Live terminal"
      aria-valuemin={lo}
      aria-valuemax={max}
      aria-valuenow={stripRows}
      tabIndex={0}
      data-testid="convview-divider"
      onMouseDown={keepFocus}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={end}
      onPointerCancel={end}
      onKeyDown={onKeyDown}
    >
      <span className="kb-convview__grip" aria-hidden="true" />
    </div>
  );
}
