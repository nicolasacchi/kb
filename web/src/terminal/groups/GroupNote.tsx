// The line under a row when an agent made a group for it, or put it in one: what was done, and the way back. A group
// an agent made has no heading while this is the only terminal in it, so this line is all there is of it.

import type { ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "../../lib/toast";
import type { HubRow } from "../hub/termHub";
import { changeGroup, focusRowMenu, groupRefusal, moveTo } from "./groupMoves";
import { toolName } from "./MoveToGroup";
import "./groups.css";

/** For so long it says that an agent put it there. */
export const NOTE_MS = 24 * 3600 * 1000;

export function GroupNote({ row, now }: { row: HubRow; now: number }): ReactElement | null {
  const { group, groupName: name } = row;
  if (group === null || name === null) return null;
  const fresh = row.groupBy === "command" && row.groupAt !== null && now - row.groupAt * 1000 < NOTE_MS;
  return row.groupAlone || fresh ? <Note row={row} group={group} name={name} /> : null;
}

function Note({ row, group, name }: { row: HubRow; group: string; name: string }): ReactElement {
  const qc = useQueryClient();
  const { id } = row.term;
  const tool = toolName(row.groupHarness);
  const undo = (): void => {
    moveTo(qc, { term: id }, null)
      .catch((e: unknown) => toast.err(`Not undone: ${groupRefusal(e)}`))
      .finally(() => focusRowMenu(id));
    focusRowMenu(id);
  };
  const keep = (): void => {
    changeGroup(qc, group, { keep: true })
      .catch((e: unknown) => toast.err(`Not kept: ${groupRefusal(e)}`))
      .finally(() => focusRowMenu(id));
  };
  return (
    <div className="kb-groupnote" data-testid="group-note" data-alone={row.groupAlone ? "" : undefined}>
      <p className="kb-groupnote__text">
        {row.groupAlone ? (
          <>
            {tool} made the group &ldquo;<bdi>{name}</bdi>&rdquo;
          </>
        ) : (
          <>
            {tool} put this in <bdi>{name}</bdi>
          </>
        )}
      </p>
      {row.groupAlone ? (
        <button type="button" className="kb-groupnote__btn" data-testid="group-note-keep" aria-label={`Keep the group ${name}`} onClick={keep}>
          Keep
        </button>
      ) : null}
      <button type="button" className="kb-groupnote__btn" data-testid="group-note-undo" aria-label={`Undo, take ${row.title} out of ${name}`} onClick={undo}>
        Undo
      </button>
    </div>
  );
}
