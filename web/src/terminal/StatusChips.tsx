// BHEAD - the chips row of the terminal header, shared by the desktop bar (TermHeader) and the phone
// title bar's status line. Pure presentation; lives apart from TermHeader so the phone bar can use it
// without importing the header that imports the bar.

import type { StatusChip } from "./statusChips";

/**
 * The chips row. Renders nothing at all when there are no chips. What a chip is and where its
 * value came from is in its `title` for a pointer and, as visually hidden text after the value,
 * for everyone else. A branch name sets its own direction.
 */
export function StatusChips({ chips }: { chips: StatusChip[] }) {
  if (chips.length === 0) return null;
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
          {c.label}
          <span className="kb-term__sr">{`, ${c.title}`}</span>
        </li>
      ))}
    </ul>
  );
}
