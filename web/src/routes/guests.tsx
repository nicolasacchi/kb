import { useMemo, useRef, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { GUEST_OVERVIEW_POLL_MS, useGuest } from "../hooks/useGuest";
import { useGuestActions } from "../hooks/useGuestActions";
import { useIdentity } from "../hooks/useArtifactHost";
import { useNowTick } from "../hooks/useNowTick";
import {
  agoText,
  cleanText,
  issueCommand,
  keepOrder,
  SESSIONS_FLAG,
  SESSIONS_HINT_AFTER,
  SESSIONS_HINT_BEFORE,
} from "../lib/guestBoard";
import { Activity } from "../components/guests/Activity";
import { DropsDecided } from "../components/guests/DropsDecided";
import { DropsWaiting } from "../components/guests/DropsWaiting";
import { GrantCard } from "../components/guests/GrantCard";
import { TierHeader } from "../components/guests/TierHeader";
import "../styles/guests.css";

// GSPA2 adds the drops: "Waiting for you" between the tier header and the keys, and "Decided" under the activity.
// GSPA1 — the Guests board: WHO holds a key, WHAT each key can reach, WHAT it
// did, HOW MUCH left this machine, WHEN it ends, and the button that stops it.
// Server state rides TanStack Query and is re-read when `guest.updated`
// arrives over the existing SSE bridge (#23/#24: no stream of its own); the
// activity feed is not read again by an event or a timer. Everything
// shown is surfaced, never scored. The page never widens access on its own:
// Resume is the only widening control and is disabled unless this browser
// session is admitted.
export default function GuestsRoute() {
  useDocumentTitle("Guests");
  const data = useGuest();
  const identity = useIdentity();
  const actions = useGuestActions();
  const now = useNowTick(15_000);
  const admitted = identity?.guest?.admitted === true;
  // The cards are ordered ONCE per visit (live, paused, ended), then keep their places: a key that appears later
  // goes last, one that is gone is dropped, and a change of state never moves a card, so a button the operator aimed
  // at is still under the finger when it is tapped (a guest can change its own state by spending its budget).
  const order = useRef<string[]>([]);
  const grants = useMemo(() => {
    const r = keepOrder(order.current, data.overview?.grants ?? []);
    order.current = r.ids;
    return r.grants;
  }, [data.overview]);
  // The ages on the board advance with the clock: an overview older than two polls says how old it is.
  const asOfStale = data.updatedAt > 0 && now - data.updatedAt > 2 * GUEST_OVERVIEW_POLL_MS;

  let body: ReactNode = null;
  if (data.status === "loading") {
    body = <StateCard kind="loading" title="Loading guests" />;
  } else if (data.status === "off") {
    body = (
      <StateCard
        kind="empty"
        title="The guest tier is off"
        reason="This daemon does not serve guests. Set enabled = true in its [guest] config section to turn it on."
      />
    );
  } else if (data.status === "denied") {
    body = (
      <StateCard
        kind="refused"
        title="Guests are not readable here"
        reason={`The daemon answered ${data.deniedStatus ?? 403}: this caller may not read the guest tier.`}
      />
    );
  } else if (data.status === "error") {
    body = (
      <StateCard
        kind="degraded"
        title="Could not read guests"
        reason={data.error ?? undefined}
        actions={[{ label: "Try again", onClick: data.retry, key: "retry" }]}
      />
    );
  } else if (data.unmounted !== null) {
    body = (
      <div data-testid="guests-unmounted">
        <StateCard
          kind="degraded"
          title="The guest tier is on but not running"
          reason="It was refused when the daemon started, so no key works. Fix the problems below and restart the daemon."
        />
        <ul className="kb-guests__plain kb-guests__problems" data-testid="guests-problems-list">
          {data.unmounted.problems.map((p, i) => (
            <li key={i}>{cleanText(p)}</li>
          ))}
        </ul>
      </div>
    );
  } else if (data.overview !== null) {
    const o = data.overview;
    body = (
      <>
        {data.refreshError !== null && (
          <p className="kb-guests__err" role="alert" data-testid="guests-refresh-error">
            Could not refresh the board: {data.refreshError}. What is shown was read {agoText(Math.floor(data.updatedAt / 1000), now)}.{" "}
            <button type="button" className="kb-guests__btn" onClick={data.retry}>
              Try again
            </button>
          </p>
        )}
        {data.refreshError === null && asOfStale && (
          <p className="kb-guests__caption" role="status" data-testid="guests-as-of">
            What is shown was read {agoText(Math.floor(data.updatedAt / 1000), now)}.
          </p>
        )}
        <TierHeader overview={o} admitted={admitted} actions={actions} now={now} />
        <DropsWaiting admitted={admitted} actions={actions} now={now} />
        <section className="kb-guests__keys" aria-labelledby="kb-guests-keys-h">
          <h2 id="kb-guests-keys-h" className="kb-guests__h2">
            Keys <span className="kb-guests__count">{grants.length}</span>
          </h2>
          {grants.length > 0 ? (
            <ul className="kb-guests__cards" data-testid="guests-cards">
              {grants.map((g) => (
                <GrantCard key={g.id} grant={g} overview={o} admitted={admitted} actions={actions} now={now} />
              ))}
            </ul>
          ) : o.store.ok ? (
            <>
              <StateCard
                kind="empty"
                title="No keys yet"
                reason="A key is made on the command line and shown once. Do not paste it into a chat."
                cli={issueCommand(o.ceiling)}
              />
              {o.sessions?.enabled === true && (
                <p className="kb-guests__caption" data-testid="guests-sessions-hint">
                  {SESSIONS_HINT_BEFORE}
                  <span className="kb-guests__mono">{SESSIONS_FLAG}</span>
                  {SESSIONS_HINT_AFTER}
                </p>
              )}
            </>
          ) : (
            <p className="kb-guests__quiet">The keys cannot be listed while the key store is unreadable.</p>
          )}
        </section>
        <Activity grants={grants} headSeq={o.head_seq} now={now} />
        <DropsDecided admitted={admitted} actions={actions} now={now} />
      </>
    );
  }

  return (
    <div className="kb-guests" data-testid="guests-board">
      <PageHeader
        size="title"
        title="Guests"
        meta={
          <Link to="/sessions" className="kb-guests__back">
            All sessions
          </Link>
        }
        lede="Agents that are not yours, each with a key. Who holds one, what it can reach, what it did, what left this machine and when it ends."
      />
      {body}
    </div>
  );
}
