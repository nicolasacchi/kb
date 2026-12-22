// GSPA2 — "Decided": the drops that are no longer waiting, under the activity feed and collapsed until asked.
// Newest first, by the daemon's cursor. A promoted drop links to its document; a rejected one says who rejected
// it, when and why, and offers Restore while its text still exists (the daemon deletes the text 30 days after
// the decision); a drop the agent withdrew says so. A reject that did not come from this page says that too.
//
// The list is frozen for the visit: a decision that lands while it is open is counted ("N newer") and shown only
// when the operator asks, so a Restore button never slides away from the pointer. Restore widens (a rejected
// drop is pending again), so it is disabled with its caption unless this browser session is admitted.

import { useRef, useState } from "react";
import { Link } from "react-router-dom";
import { restoreGuestDrop, type GuestDrop } from "../../api/guest";
import type { GuestActions } from "../../hooks/useGuestActions";
import { useGuestDecidedDrops } from "../../hooks/useGuestDrops";
import { artifactHref } from "../../lib/artifactHref";
import {
  cleanText,
  decidedText,
  DROP_TEXT_HIDDEN_TEXT,
  mergeFrozen,
  NOT_ADMITTED_RESTORE_TEXT,
  restorable,
} from "../../lib/guestBoard";
import { GuestText } from "./GuestText";

export interface DropsDecidedProps {
  admitted: boolean;
  actions: GuestActions;
  now: number;
}

function DecidedRow({ drop, admitted, actions, now, onRestored }: { drop: GuestDrop; admitted: boolean; actions: GuestActions; now: number; onRestored: (id: string) => void }) {
  const key = `restore:${drop.id}`;
  const busy = actions.busy(key);
  const err = actions.error(key);
  const canRestore = restorable(drop, now);
  const p = drop.promoted;
  const reason = drop.decided?.reason;
  return (
    <li className="kb-guests__decided" data-testid="guests-decided" data-drop-id={drop.id} data-state={drop.state}>
      <p className="kb-guests__line">
        {decidedText(drop, now)}
        {drop.state === "promoted" && p !== null && p.kb !== null && p.rel !== null && (
          <>
            {" "}
            to <Link to={artifactHref(p.kb, p.rel)}>{`${cleanText(p.kb)}/${cleanText(p.rel)}`}</Link>
          </>
        )}
        .
      </p>
      <p className="kb-guests__line">
        {drop.title !== undefined ? <GuestText text={drop.title} /> : <span className="kb-guests__quiet">{DROP_TEXT_HIDDEN_TEXT}</span>}{" "}
        from {cleanText(drop.grant_label)} <span className="kb-guests__id">{cleanText(drop.grant)}</span>
      </p>
      {drop.state === "rejected" && reason !== undefined && reason !== "" && (
        <p className="kb-guests__line" data-testid="guests-decided-reason">
          Reason: <GuestText text={reason} />
        </p>
      )}
      {drop.state === "rejected" && (
        <div className="kb-guests__card-foot">
          {canRestore ? (
            <>
              <button
                type="button"
                className="kb-guests__btn"
                disabled={!admitted || busy}
                aria-describedby={!admitted ? `kb-guests-restore-${drop.id}-note` : undefined}
                data-testid="guests-restore"
                onClick={() =>
                  void actions.run(key, async () => {
                    await restoreGuestDrop(drop.id);
                    onRestored(drop.id);
                  })
                }
              >
                Restore
              </button>
              <p className="kb-guests__caption">The text is deleted 30 days after the decision.</p>
            </>
          ) : (
            <p className="kb-guests__caption" data-testid="guests-restore-gone">
              The text was deleted 30 days after the decision, so it cannot be restored.
            </p>
          )}
          {!admitted && canRestore && (
            <p id={`kb-guests-restore-${drop.id}-note`} className="kb-guests__caption" role="note" data-testid="guests-restore-caption">
              {NOT_ADMITTED_RESTORE_TEXT}
            </p>
          )}
          {err && (
            <p className="kb-guests__err" role="alert" data-testid="guests-restore-error">
              {err}
            </p>
          )}
        </div>
      )}
    </li>
  );
}

export function DropsDecided({ admitted, actions, now }: DropsDecidedProps) {
  const [open, setOpen] = useState(false);
  const [, bump] = useState(0);
  const [restored, setRestored] = useState<ReadonlySet<string>>(new Set());
  const feed = useGuestDecidedDrops(open);
  const shown = useRef<string[]>([]);
  const seen = useRef(new Map<string, GuestDrop>());

  for (const d of feed.drops) seen.current.set(d.id, d);
  const merged = mergeFrozen(shown.current, feed.drops.map((d) => d.id));
  shown.current = merged.shown;

  const toggle = () => {
    if (open) {
      shown.current = [];
      seen.current = new Map();
    }
    setOpen((v) => !v);
  };
  const showNewer = () => {
    shown.current = feed.drops.map((d) => d.id);
    bump((n) => n + 1);
  };

  return (
    <section className="kb-guests__decided-block" aria-labelledby="kb-guests-decided-h" data-testid="guests-decided-block">
      <h2 id="kb-guests-decided-h" className="kb-guests__h2">
        <button type="button" className="kb-guests__disclose" aria-expanded={open} aria-controls="kb-guests-decided-body" onClick={toggle} data-testid="guests-decided-toggle">
          Decided
        </button>
      </h2>
      {open && (
        <div id="kb-guests-decided-body" data-testid="guests-decided-body">
          {feed.status === "loading" && <p className="kb-guests__quiet">Loading the decided drops.</p>}
          {feed.status === "off" && <p className="kb-guests__quiet">The guest tier is off on this daemon.</p>}
          {feed.status === "denied" && <p className="kb-guests__quiet">This caller may not read the drops.</p>}
          {feed.status === "error" && (
            <p className="kb-guests__err" role="alert" data-testid="guests-decided-error">
              Could not read the decided drops: {feed.error}{" "}
              <button type="button" className="kb-guests__btn" onClick={feed.retry}>
                Try again
              </button>
            </p>
          )}
          {feed.pageError !== null && (
            <p className="kb-guests__err" role="alert" data-testid="guests-decided-page-error">
              Could not read the next page: {feed.pageError}{" "}
              <button type="button" className="kb-guests__btn" onClick={feed.retry}>
                Try again
              </button>
            </p>
          )}
          {merged.newer > 0 && (
            <button type="button" className="kb-guests__btn kb-guests__btn--newer" data-testid="guests-decided-newer" onClick={showNewer}>
              {merged.newer} newer decided
            </button>
          )}
          {feed.status === "ready" && merged.shown.length === 0 && (
            <p className="kb-guests__quiet" data-testid="guests-decided-empty">
              Nothing has been decided yet.
            </p>
          )}
          <ul className="kb-guests__droplist">
            {merged.shown.map((id) => {
              // A decided drop never leaves the daemon's list; one that does has gone back to waiting.
              const d = feed.drops.find((x) => x.id === id);
              if (d === undefined || restored.has(id)) {
                if (seen.current.get(id) === undefined) return null;
                return (
                  <li key={id} className="kb-guests__dropstub" data-testid="guests-decided-restored" data-drop-id={id}>
                    This drop is waiting for you again.
                  </li>
                );
              }
              return (
                <DecidedRow
                  key={id}
                  drop={d}
                  admitted={admitted}
                  actions={actions}
                  now={now}
                  onRestored={(rid) => setRestored((s) => new Set(s).add(rid))}
                />
              );
            })}
          </ul>
          {feed.hasMore && (
            <button type="button" className="kb-guests__btn" disabled={feed.loadingMore} data-testid="guests-decided-older" onClick={feed.loadMore}>
              Older
            </button>
          )}
        </div>
      )}
    </section>
  );
}

export default DropsDecided;
