// One message to several terminals: what the choice adds to the list of the Terminals page. Each of these is
// nothing at all until the choice is on, so the list is then the one it always was.

import type { ReactElement } from "react";
import type { HubRow } from "../hub/termHub";
import { canChoose, chosenNote, resultNote } from "./manyModel";
import { chooseMany, hasMessage, sameMessage, useMany } from "./manyStore";
import "./many.css";

const noteId = (termId: string): string => `kb-many-note-${termId}`;

/** The box of a row that can take a message. */
export function ManyCheck({ row }: { row: HubRow }): ReactElement | null {
  const { id } = row.term;
  const on = useMany((s) => s.on);
  const chosen = useMany((s) => s.chosen.has(id));
  const sending = useMany((s) => s.sending);
  if (!on || !canChoose(row)) return null;
  return (
    <label className="kb-many__check">
      <input
        type="checkbox"
        data-testid="many-check"
        checked={chosen}
        // Not `disabled`: the box keeps the focus it may hold.
        aria-disabled={sending || undefined}
        aria-label={`Send to ${row.title}`}
        aria-describedby={noteId(id)}
        onChange={(e) => chooseMany([id], e.target.checked)}
      />
    </label>
  );
}

/** Under a row: what the message will meet there, then what came of it. */
export function ManyNote({ row }: { row: HubRow }): ReactElement | null {
  const { id } = row.term;
  const on = useMany((s) => s.on);
  const chosen = useMany((s) => s.chosen.has(id));
  const result = useMany((s) => s.results.get(id));
  if (!on) return null;
  const note = result !== undefined ? resultNote(result) : chosen && canChoose(row) ? chosenNote(row) : null;
  if (note === null) return null;
  return (
    <p className="kb-many__note" id={noteId(id)} data-testid="many-note" data-result={result?.kind}>
      {note}
    </p>
  );
}

/** In the header of a project, or of a named group (`noun`): all of its terminals that can take the message and do not have it yet. */
export function ManyAll({ project, rows, noun = "project" }: { project: string; rows: readonly HubRow[]; noun?: "project" | "group" }): ReactElement | null {
  const on = useMany((s) => s.on);
  const chosen = useMany((s) => s.chosen);
  const results = useMany((s) => s.results);
  const same = useMany(sameMessage);
  const sending = useMany((s) => s.sending);
  if (!on) return null;
  const ids = rows.filter((r) => canChoose(r) && !(same && hasMessage(results.get(r.term.id)))).map((r) => r.term.id);
  if (ids.length === 0) return null;
  const count = ids.filter((id) => chosen.has(id)).length;
  return (
    <label className="kb-many__all">
      <input
        type="checkbox"
        data-testid="many-all"
        checked={count === ids.length}
        ref={(el) => {
          if (el !== null) el.indeterminate = count > 0 && count < ids.length;
        }}
        aria-disabled={sending || undefined}
        aria-label={`All of this ${noun}, ${project}`}
        onChange={(e) => chooseMany(ids, e.target.checked)}
      />
      <span>All of this {noun}</span>
    </label>
  );
}
