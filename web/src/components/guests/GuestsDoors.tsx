// GSPA1 — the two doors to the Guests board: a link in the Worklog head and a
// row in the phone More sheet. Both render ONLY when `/api/identity` says the
// tier is on (`guest.enabled === true`; optional chaining because an older
// daemon or a test mock omits the field). Off: nothing is rendered and no
// request is made, so every existing page's DOM is unchanged.
//
// GSPA2 — with the tier on, a door also shows how many drops wait for the
// operator, when that is not zero. The number comes from the board's own
// overview read (`pending_drops`, shared query key): a count and nothing a
// guest wrote. The read happens inside the part that is only mounted when the
// tier is on, so a door that is not rendered never asks for it.

import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useGuestPendingCount } from "../../hooks/useGuestDrops";
import { dropsWaitText } from "../../lib/guestBoard";
import "../../styles/guests.css";

function useGuestEnabled(): boolean {
  return useIdentity()?.guest?.enabled === true;
}

/** The waiting count as the doors show it: nothing at zero, and nothing while it is not known. */
function WaitingBadge({ n }: { n: number | null }) {
  if (n === null || n <= 0) return null;
  return (
    <span className="kb-guests-link__count" data-testid="guests-waiting-count">
      {n}
    </span>
  );
}

function GuestsLinkOn({ phone }: { phone: boolean }) {
  const n = useGuestPendingCount(true);
  return (
    <Link
      to="/guests"
      className={`kb-guests-link${phone ? " kb-guests-link--phone" : ""}`}
      data-testid="sessions-guests-link"
      aria-label={n !== null && n > 0 ? `Guests, ${dropsWaitText(n)}` : undefined}
      title="Guests board: who holds a key, what it reached, and the stop button"
    >
      Guests
      <WaitingBadge n={n} />
    </Link>
  );
}

export function GuestsLink({ phone = false }: { phone?: boolean }) {
  if (!useGuestEnabled()) return null;
  return <GuestsLinkOn phone={phone} />;
}

function GuestsNavRowOn({ onNavigate }: { onNavigate: () => void }) {
  const n = useGuestPendingCount(true);
  return (
    <Link
      to="/guests"
      className="kb-navlist__row"
      data-testid="navlist-guests"
      aria-label={n !== null && n > 0 ? `Guests, ${dropsWaitText(n)}` : undefined}
      onClick={onNavigate}
    >
      <span className="kb-navlist__glyph" aria-hidden="true">
        <Icon.Lock />
      </span>
      <span className="kb-navlist__label">Guests</span>
      <WaitingBadge n={n} />
    </Link>
  );
}

export function GuestsNavRow({ onNavigate }: { onNavigate: () => void }) {
  if (!useGuestEnabled()) return null;
  return <GuestsNavRowOn onNavigate={onNavigate} />;
}
