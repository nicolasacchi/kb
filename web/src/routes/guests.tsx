import { useMemo, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useGuest } from "../hooks/useGuest";
import { useGuestActions } from "../hooks/useGuestActions";
import { useIdentity } from "../hooks/useArtifactHost";
import { useNowTick } from "../hooks/useNowTick";
import { issueCommand, orderGrants } from "../lib/guestBoard";
import { displayName } from "../terminal/files/displayName";
import { Activity } from "../components/guests/Activity";
import { GrantCard } from "../components/guests/GrantCard";
import { TierHeader } from "../components/guests/TierHeader";
import "../styles/guests.css";

// GSPA1 — the Guests board: WHO holds a key, WHAT each key can reach, WHAT it
// did, HOW MUCH left this machine, WHEN it ends, and the button that stops it.
// Server state rides TanStack Query and is re-read when `guest.updated`
// arrives over the existing SSE bridge (#23/#24: no stream of its own); the
// activity feed is the one read that never refetches by itself. Everything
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
  const grants = useMemo(() => orderGrants(data.overview?.grants ?? []), [data.overview]);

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
    body = <StateCard kind="degraded" title="Could not read guests" reason={data.error ?? undefined} />;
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
            <li key={i}>{displayName(p)}</li>
          ))}
        </ul>
      </div>
    );
  } else if (data.overview !== null) {
    const o = data.overview;
    body = (
      <>
        <TierHeader overview={o} admitted={admitted} actions={actions} now={now} />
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
            <StateCard
              kind="empty"
              title="No keys yet"
              reason="A key is made on the command line and shown once. Do not paste it into a chat."
              cli={issueCommand(o.ceiling)}
            />
          ) : (
            <p className="kb-guests__quiet">The keys cannot be listed while the key store is unreadable.</p>
          )}
        </section>
        <Activity grants={grants} headSeq={o.head_seq} now={now} />
      </>
    );
  }

  return (
    <div className="kb-guests" data-testid="guests-board">
      <PageHeader
        size="title"
        title="guests"
        meta={
          <Link to="/sessions" className="kb-guests__back">
            sessions
          </Link>
        }
        lede="Agents that are not yours, each with a key. Who holds one, what it can reach, what it did, what left this machine and when it ends."
      />
      {body}
    </div>
  );
}
