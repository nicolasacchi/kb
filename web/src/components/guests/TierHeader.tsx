// GSPA1 — the tier header of the Guests board: what is running, on which Host,
// which corpora a key can ever name, which are blocked and why, whether drops
// are on, the notices that need the operator's eye (each absent when fine) and
// the one global button, Pause all / Resume all.

import { Notice } from "@kb/ui/Notice";
import { pauseGuest, resumeGuest, type GuestOverview } from "../../api/guest";
import { useResumeHold, type GuestActions } from "../../hooks/useGuestActions";
import {
  cleanText,
  dropsWaitText,
  EDGE_WARNING_TEXT,
  NOT_ADMITTED_TEXT,
  PAUSE_CAPTION,
  pauseLine,
  refusedNotice,
  sessionsTierLine,
} from "../../lib/guestBoard";

/** Why Pause all is off when the record of pauses cannot be read. */
export const PAUSE_OFF_UNREADABLE_TEXT = "Pause all is off until the record of pauses can be read: every key is already treated as paused.";

export interface TierHeaderProps {
  overview: GuestOverview;
  admitted: boolean;
  actions: GuestActions;
  now: number;
}

export function TierHeader({ overview, admitted, actions, now }: TierHeaderProps) {
  const pausedAll = overview.paused_all !== null;
  const key = pausedAll ? "resume:all" : "pause:all";
  const unreadable = overview.ledger_unreadable !== null;
  // A Resume that has just taken the place of a Pause stays disabled for a second: a second tap on the same spot
  // must never undo the stop.
  const held = useResumeHold(pausedAll ? "resume" : "pause");
  // Resume is the only widening control: it needs this browser session. Pause never does.
  const blockedByAdmission = pausedAll && !admitted;
  const offUnreadable = unreadable && !pausedAll;
  const disabled = actions.busy(key) || held || blockedByAdmission || offUnreadable;
  const err = actions.error(key);
  const refused = refusedNotice(overview.preauth, now);
  const sessionsLine = sessionsTierLine(overview.sessions);
  return (
    <section className="kb-guests__tier" aria-label="Guest tier" data-testid="guests-tier">
      <div className="kb-guests__tier-top">
        <button
          type="button"
          className={`kb-guests__btn kb-guests__btn--pause${pausedAll ? " is-on" : ""}`}
          aria-pressed={pausedAll}
          aria-describedby={offUnreadable ? "kb-guests-pause-caption kb-guests-pause-off" : "kb-guests-pause-caption"}
          disabled={disabled}
          data-testid="guests-pause-all"
          onClick={() => void actions.run(key, () => (pausedAll ? resumeGuest() : pauseGuest()))}
        >
          {pausedAll ? "Resume all" : "Pause all"}
        </button>
        <p className="kb-guests__state" data-testid="guests-state">
          {pausedAll ? "Everything is paused." : "The guest tier is on."}
          {overview.hostname !== null && (
            <>
              {" "}
              Host <span className="kb-guests__mono">{cleanText(overview.hostname)}</span>.
            </>
          )}
        </p>
      </div>
      <p id="kb-guests-pause-caption" className="kb-guests__caption" data-testid="guests-pause-caption">
        {PAUSE_CAPTION}
      </p>
      {offUnreadable && (
        <p id="kb-guests-pause-off" className="kb-guests__caption" role="note" data-testid="guests-pause-off-caption">
          {PAUSE_OFF_UNREADABLE_TEXT}
        </p>
      )}
      {blockedByAdmission && (
        <p className="kb-guests__caption" role="note" data-testid="guests-resume-caption">
          {NOT_ADMITTED_TEXT}
        </p>
      )}
      {err && (
        <p className="kb-guests__err" role="alert" data-testid="guests-pause-error">
          {err}
        </p>
      )}
      {overview.paused_all !== null && (
        <p className="kb-guests__line" data-testid="guests-paused-all">
          Every key is {pauseLine(overview.paused_all)}.
        </p>
      )}

      <div className="kb-guests__notices">
        {overview.edge_warning && (
          <Notice tone="danger" attrs={{ "data-testid": "guests-edge-warning" }}>
            {EDGE_WARNING_TEXT}
          </Notice>
        )}
        {!overview.store.ok && (
          <Notice tone="danger" attrs={{ "data-testid": "guests-store-warning" }}>
            The key store cannot be read, so every key is refused.
          </Notice>
        )}
        {unreadable && (
          <Notice tone="danger" attrs={{ "data-testid": "guests-ledger-warning" }}>
            The record of pauses cannot be read, so every key is treated as paused. {cleanText(overview.ledger_unreadable ?? "")}
          </Notice>
        )}
        {!overview.budget_built && (
          <Notice tone="warn" attrs={{ "data-testid": "guests-budget-warning" }}>
            The daily budgets are not built yet. The guest surface answers “unavailable” until they are.
          </Notice>
        )}
        {overview.problems.length > 0 && (
          <Notice tone="warn" attrs={{ "data-testid": "guests-problems" }}>
            {overview.problems.map((x) => cleanText(x)).join("; ")}
          </Notice>
        )}
        {refused !== null && (
          <Notice tone="info" attrs={{ "data-testid": "guests-refused" }}>
            {refused}
          </Notice>
        )}
      </div>

      <dl className="kb-guests__facts" data-testid="guests-facts">
        <div>
          <dt>Corpora a key can name</dt>
          <dd data-testid="guests-ceiling">
            {overview.ceiling.length > 0 ? overview.ceiling.map((x) => cleanText(x)).join(", ") : "none"}
          </dd>
        </div>
        {overview.blocked.length > 0 && (
          <div>
            <dt>Blocked corpora</dt>
            <dd>
              <ul className="kb-guests__plain" data-testid="guests-blocked">
                {overview.blocked.map((b) => (
                  <li key={b.kb}>
                    <span className="kb-guests__mono">{cleanText(b.kb)}</span>: {cleanText(b.why)}
                  </li>
                ))}
              </ul>
            </dd>
          </div>
        )}
        <div>
          <dt>Drops</dt>
          <dd data-testid="guests-drops">
            {overview.drops.enabled
              ? "on: a key can be allowed to file text for you to review"
              : `off${overview.drops.why_not ? `: ${cleanText(overview.drops.why_not)}` : ""}`}
          </dd>
          <dd data-testid="guests-drops-pending">{dropsWaitText(overview.pending_drops)}</dd>
        </div>
        {sessionsLine !== null && (
          <div>
            <dt>Sessions</dt>
            <dd data-testid="guests-sessions-tier">{sessionsLine}</dd>
          </div>
        )}
      </dl>
    </section>
  );
}

export default TierHeader;
