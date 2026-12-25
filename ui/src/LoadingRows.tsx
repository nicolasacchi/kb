// Quiet placeholder rows for a list that is still loading. The room is taken at once and has the height the list
// will have, so nothing jumps when the rows arrive; the bars and the words come only after a short wait, so a
// fast answer flashes nothing.

import { useEffect, useState } from "react";
import "./loadingrows.css";

/** A wait shorter than this shows nothing but the empty room. */
export const LOADING_ROWS_DELAY_MS = 150;

export interface LoadingRowsProps {
  /** How many rows to keep room for. */
  rows?: number;
  /** The height of one final row, any CSS length (`"var(--row-h)"`, `"44px"`). */
  rowHeight?: string;
  /** What is loading, for a screen reader: "Loading sessions". */
  label?: string;
}

export function LoadingRows({ rows = 6, rowHeight = "var(--touch-min)", label = "Loading" }: LoadingRowsProps) {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    const t = setTimeout(() => setShown(true), LOADING_ROWS_DELAY_MS);
    return () => clearTimeout(t);
  }, []);
  // The live region is there from the start and its text arrives later: that change is what gets announced.
  return (
    <div className="kb-loadrows" role="status" data-shown={shown ? "true" : "false"}>
      <span className="kb-loadrows__sr">{shown ? label : ""}</span>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className="kb-loadrows__row" style={{ height: rowHeight }} aria-hidden="true">
          <span className="kb-loadrows__bar" />
        </div>
      ))}
    </div>
  );
}
