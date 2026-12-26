// BHEAD - the chips row of the terminal header, shared by the desktop bar (TermHeader) and the phone
// title bar's status line. Pure presentation; lives apart from TermHeader so the phone bar can use it
// without importing the header that imports the bar.

import { useContext } from "react";
import { ModelSwitchContext } from "./model/context";
import type { StatusChip } from "./statusChips";

/**
 * The chips row. Renders nothing at all when there are no chips. What a chip is and where its
 * value came from is in its `title` for a pointer and, as visually hidden text after the value,
 * for everyone else. A branch name sets its own direction. The model is a button where the pane can change it.
 */
export function StatusChips({ chips }: { chips: StatusChip[] }) {
  const changeModel = useContext(ModelSwitchContext);
  if (chips.length === 0) return null;
  const words = (c: StatusChip) => (
    <>
      {c.label}
      <span className="kb-term__sr">{`, ${c.title}`}</span>
    </>
  );
  return (
    <ul className="kb-term__chips" data-testid="kb-term-status-chips">
      {chips.map((c) => (
        <li
          key={c.id}
          className={`kb-term__schip kb-term__schip--${c.id}`}
          data-chip={c.id}
          data-level={c.level}
          title={c.title}
          dir={c.id === "branch" ? "auto" : undefined}
        >
          {c.id === "model" && changeModel !== null ? (
            <button type="button" className="kb-term__schip-btn" data-testid="kb-term-model" aria-haspopup="dialog" onClick={changeModel}>
              {words(c)}
            </button>
          ) : (
            words(c)
          )}
        </li>
      ))}
    </ul>
  );
}
