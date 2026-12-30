// WAYS-SEEN - the sessions of one conversation in the Worklog: one row with its name and how many ways it has, closed
// until it is pressed. It stands where the most recent of them stands. The same with days and with a named group.

import { useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { familyCount, foldFamilies, type FamilyRow } from "../../lib/sessionWays";
import "../sessions/ways.css";

interface Member {
  session_id: string;
  display_name: string;
  family?: string;
  way_count?: number;
}

/** What the page's Tab stop calls the row of a family. No session has such an id. */
const familyId = (head: Member): string => `family:${head.family ?? head.session_id}`;

/** Every row that can hold the Tab stop, in order. Those of a closed family are in it too: `useRowRoving` forgets none. */
export const rowIds = (rows: readonly Member[]): string[] =>
  foldFamilies(rows).flatMap((f) => (f.all.length === 1 ? [f.head.session_id] : [familyId(f.head), ...f.all.map((s) => s.session_id)]));

export interface WorklogRowsProps<T extends Member> {
  rows: readonly T[];
  /** The session, or the family, the page's Tab stop is on. */
  stop: string | null;
  /** When the most recent one was, in the words of its own row. */
  time: (head: T) => string;
  /** `family`: it stands under the row of its family. */
  row: (s: T, stop: boolean, family: boolean) => ReactNode;
}

/** The rows of a list, one for each conversation. */
export function WorklogRows<T extends Member>({ rows, stop, time, row }: WorklogRowsProps<T>): ReactElement {
  return (
    <>
      {foldFamilies(rows).map((f) =>
        f.all.length === 1 ? row(f.head, f.head.session_id === stop, false) : <Family key={familyId(f.head)} f={f} stop={stop} time={time} row={row} />,
      )}
    </>
  );
}

function Family<T extends Member>({ f, stop, time, row }: Omit<WorklogRowsProps<T>, "rows"> & { f: FamilyRow<T> }): ReactElement {
  const [open, setOpen] = useState(false);
  const id = familyId(f.head);
  // The conversation is called after its first session, where that one is listed.
  const name = (f.all.find((s) => s.session_id === f.head.family) ?? f.head).display_name;
  const own = stop === id || (!open && f.all.some((s) => s.session_id === stop));
  return (
    <li className="kb-wlog__family" data-testid="worklog-family" data-family={f.head.family}>
      <div className="kb-wlog__item" data-session-id={id}>
        <button
          type="button"
          className="kb-wlog__row kb-wlog__row--family"
          aria-expanded={open}
          tabIndex={own ? 0 : -1}
          data-testid="worklog-family-row"
          onClick={() => setOpen(!open)}
        >
          <span className="kb-wlog__name" dir="auto">
            {name}
          </span>
          <span className="kb-wlog__facts">
            <Icon.Chevron className="kb-wlog__turn" aria-hidden="true" width={12} height={12} /> {[familyCount(f), time(f.head)].filter((w) => w !== "").join(" \u00b7 ")}
          </span>
        </button>
      </div>
      {open ? <ul className="kb-wlog__list kb-wlog__ways">{f.all.map((s) => row(s, s.session_id === stop, true))}</ul> : null}
    </li>
  );
}
