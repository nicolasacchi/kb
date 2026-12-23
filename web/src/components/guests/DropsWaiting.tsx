// GSPA2 — "Waiting for you (N)": every pending drop, oldest first (the one that has waited longest leads), one row
// each. A row names the drop by the quoted title, the key that filed it, when, and how big. Opening a row expands it
// in place, one at a time; the open one is `?drop=<id>` in the URL so a link can point at it.
//
// The rows are ordered ONCE per visit: an id keeps its place, a drop that appears later goes last, and a drop that
// leaves the daemon's list of pending ones stays where it was as a line that says so. A refresh therefore never
// moves a button under the pointer, and never lets a click meant for one drop reach another: every control belongs
// to the row (and the React key) of the drop it names. What the operator has just decided is a one-line result in
// the row's place (with the link to the new document); the Decided block below carries it from then on. That line
// follows the DAEMON: it stands while the daemon's list does not hold the id, and once the list was seen without it
// and holds it again (a Restore), the row is a normal row, in its place and counted, and the outcome is forgotten.

import { useMemo, useRef, useState } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { isGuestDropId, type GuestDrop } from "../../api/guest";
import type { GuestActions } from "../../hooks/useGuestActions";
import { useGuestPendingDrops } from "../../hooks/useGuestDrops";
import { artifactHref } from "../../lib/artifactHref";
import {
  agoText,
  bytesText,
  cleanText,
  DROP_TEXT_HIDDEN_TEXT,
  DROPS_DENIED_TEXT,
  dropKeyNote,
  keepDropOrder,
  newMarkMemo,
  remark,
  standingMarks,
} from "../../lib/guestBoard";
import { DropPanel, type DropOutcome } from "./DropPanel";
import { GuestText } from "./GuestText";

export interface DropsWaitingProps {
  admitted: boolean;
  actions: GuestActions;
  now: number;
}

/** The query parameter that names the open drop. */
export const DROP_PARAM = "drop";

function RowHead({ drop, open, controls, onToggle, now }: { drop: GuestDrop; open: boolean; controls: string; onToggle: () => void; now: number }) {
  const note = dropKeyNote(drop.grant_state);
  return (
    <button
      type="button"
      className="kb-guests__droprow"
      aria-expanded={open}
      aria-controls={controls}
      data-testid="guests-drop-head"
      onClick={onToggle}
    >
      <span className="kb-guests__droptitle">
        {drop.title !== undefined ? <GuestText text={drop.title} /> : <span className="kb-guests__quiet">{DROP_TEXT_HIDDEN_TEXT}</span>}
      </span>
      <span className="kb-guests__dropmeta">
        {cleanText(drop.grant_label)} <span className="kb-guests__id">{cleanText(drop.grant)}</span>, {agoText(drop.created, now)},{" "}
        {bytesText(drop.bytes)}
        {note !== null && <span className="kb-guests__warn"> {note}</span>}
      </span>
    </button>
  );
}

export function DropsWaiting({ admitted, actions, now }: DropsWaitingProps) {
  const pending = useGuestPendingDrops(true);
  const [params, setParams] = useSearchParams();
  const [outcomes, setOutcomes] = useState<ReadonlyMap<string, DropOutcome>>(new Map());

  // The order and the last-seen copy of every drop of this visit.
  const order = useRef<string[]>([]);
  const seen = useRef(new Map<string, GuestDrop>());
  const ids = useMemo(() => {
    for (const d of pending.drops) seen.current.set(d.id, d);
    order.current = keepDropOrder(order.current, pending.drops);
    return order.current;
  }, [pending.drops]);
  const live = useMemo(() => new Set(pending.drops.map((d) => d.id)), [pending.drops]);
  // Which outcomes still stand, by what the daemon's list says (see the header).
  const memo = useRef(newMarkMemo());
  const standing = useMemo(() => standingMarks(outcomes.keys(), live, memo.current), [outcomes, live]);

  const asked = params.get(DROP_PARAM);
  const openId = asked !== null && isGuestDropId(asked) && ids.includes(asked) && live.has(asked) && !standing.has(asked) ? asked : null;

  const setOpen = (id: string | null) => {
    setParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        if (id === null) next.delete(DROP_PARAM);
        else next.set(DROP_PARAM, id);
        return next;
      },
      { replace: true },
    );
  };

  const onDecided = (id: string, outcome: DropOutcome) => {
    remark(memo.current, id);
    setOutcomes((m) => new Map(m).set(id, outcome));
    setOpen(null);
  };

  if (pending.status === "error") {
    return (
      <section className="kb-guests__waiting" aria-labelledby="kb-guests-waiting-h" data-testid="guests-waiting">
        <h2 id="kb-guests-waiting-h" className="kb-guests__h2">
          Waiting for you
        </h2>
        <p className="kb-guests__err" role="alert" data-testid="guests-waiting-error">
          Could not read the drops: {pending.error}{" "}
          <button type="button" className="kb-guests__btn" onClick={pending.retry}>
            Try again
          </button>
        </p>
      </section>
    );
  }
  if (pending.status === "denied") {
    return (
      <section className="kb-guests__waiting" aria-labelledby="kb-guests-waiting-h" data-testid="guests-waiting">
        <h2 id="kb-guests-waiting-h" className="kb-guests__h2">
          Waiting for you
        </h2>
        <p className="kb-guests__quiet" data-testid="guests-waiting-denied">
          {DROPS_DENIED_TEXT}
        </p>
      </section>
    );
  }
  if (pending.status !== "ready" || ids.length === 0) return null;

  const waiting = ids.filter((id) => live.has(id) && !standing.has(id)).length;
  return (
    <section className="kb-guests__waiting" aria-labelledby="kb-guests-waiting-h" data-testid="guests-waiting">
      <h2 id="kb-guests-waiting-h" className="kb-guests__h2">
        Waiting for you ({waiting})
      </h2>
      {pending.refreshError !== null && (
        <p className="kb-guests__err" role="alert" data-testid="guests-waiting-refresh-error">
          Could not refresh the drops: {pending.refreshError}{" "}
          <button type="button" className="kb-guests__btn" onClick={pending.retry}>
            Try again
          </button>
        </p>
      )}
      <ul className="kb-guests__droplist" data-testid="guests-droplist">
        {ids.map((id) => {
          const outcome = standing.has(id) ? outcomes.get(id) : undefined;
          const drop = seen.current.get(id);
          if (outcome !== undefined) {
            return (
              <li key={id} className="kb-guests__dropstub" data-testid="guests-drop-done" data-drop-id={id}>
                {outcome.kind === "promoted" ? (
                  <>
                    Promoted to <Link to={artifactHref(outcome.kb, outcome.rel)}>{`${cleanText(outcome.kb)}/${cleanText(outcome.rel)}`}</Link>.
                    It is under Decided now.
                  </>
                ) : (
                  <>Rejected. It is under Decided now.</>
                )}
              </li>
            );
          }
          if (!live.has(id) || drop === undefined) {
            return (
              <li key={id} className="kb-guests__dropstub" data-testid="guests-drop-gone" data-drop-id={id}>
                A drop that was here is no longer waiting: it was decided or withdrawn. It is under Decided.
              </li>
            );
          }
          const open = openId === id;
          const panelId = `kb-guests-drop-${id}`;
          return (
            <li key={id} className="kb-guests__dropitem" data-testid="guests-drop" data-drop-id={id} data-open={open}>
              <RowHead drop={drop} open={open} controls={panelId} now={now} onToggle={() => setOpen(open ? null : id)} />
              {open && (
                <div id={panelId}>
                  <DropPanel drop={drop} admitted={admitted} actions={actions} now={now} onDecided={onDecided} />
                </div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export default DropsWaiting;
