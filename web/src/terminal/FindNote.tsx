// TERMUI - the match note of the title bar's Find box: one line, in two parts, so a tight bar can
// show the number alone ("18", "0/18") and keep the words for the tooltip and for assistive tech.
// The header decides which form fits (`data-note` on the bar, `barFold.ts`); the stylesheet clips
// the words, it never removes them. The note is a status message: a new count is announced without
// taking the focus from the Find box.

import type { ReactElement } from "react";

/**
 * A note as its number and its words: "18 matches" is "18" + "matches", "0/18" is all number, "0+"
 * is the number of a search that has not seen every line, and a note that does not start with a
 * count stays whole. Pure.
 */
export function findNoteParts(note: string): { lead: string; rest: string } {
  const m = /^(\d+(?:\+|\/\d+)?)\s+(\S.*)$/.exec(note);
  return m ? { lead: m[1] as string, rest: m[2] as string } : { lead: note, rest: "" };
}

export function FindNote({ note }: { note: string }): ReactElement {
  const { lead, rest } = findNoteParts(note);
  return (
    <span className="kb-term__findnote" data-testid="kb-term-find-note" title={note || undefined} role="status">
      <span className="kb-term__findnote-lead">{lead}</span>
      {rest ? <span className="kb-term__findnote-rest"> {rest}</span> : null}
    </span>
  );
}
