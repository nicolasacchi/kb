// One line of a diff, for every place that draws one from the terminal's folder: the Changes tab as it is, and
// Review changes with the line's number as a button. The text is a text node. Memoised, and its props are plain
// values: marking lines with the mouse draws only the ones whose mark changed.

import { memo, type ReactElement } from "react";
import type { DiffLineKind } from "./diffModel";

export interface DiffLineProps {
  kind: DiffLineKind;
  text: string;
  /** The line can be commented: its place in the list, which the button carries as `data-line`. */
  at?: number;
  /** Its number; null for a line that has none. */
  no?: number | null;
  /** The one line number of the file that Tab stops at. */
  stop?: boolean;
  /** Marked for a comment. */
  picked?: boolean;
  /** The first line of a change: where "next change" goes. */
  first?: boolean;
}

export const DiffLine = memo(function DiffLine({ kind, text, at, no = null, stop = false, picked = false, first = false }: DiffLineProps): ReactElement {
  const cls = `kb-chgdiff__line kb-chgdiff__line--${kind}`;
  if (at === undefined) {
    return (
      <div className={cls} data-kind={kind}>
        {text}
      </div>
    );
  }
  return (
    <div className={`${cls} kb-chgdiff__line--num`} data-kind={kind} data-picked={picked ? "" : undefined}>
      {no === null ? (
        <span className="kb-chgdiff__no" />
      ) : (
        <button
          type="button"
          className="kb-chgdiff__no"
          data-line={at}
          data-chg-stop={first ? "" : undefined}
          tabIndex={stop ? 0 : -1}
          aria-label={`Comment on ${kind === "del" ? "removed line" : "line"} ${no}`}
        >
          {no}
        </button>
      )}
      <span className="kb-chgdiff__text">{text}</span>
    </div>
  );
});
