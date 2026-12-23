// GSPA1 — the two doors to the Guests board: a link in the Worklog head and a
// row in the phone More sheet. Both render ONLY when `/api/identity` says the
// tier is on (`guest.enabled === true`; optional chaining because an older
// daemon or a test mock omits the field). Off: nothing is rendered and no
// request is made, so every existing page's DOM is unchanged. Neither door
// reads `/api/guest`: only the board itself does.

import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useIdentity } from "../../hooks/useArtifactHost";
import "../../styles/guests.css";

function useGuestEnabled(): boolean {
  return useIdentity()?.guest?.enabled === true;
}

export function GuestsLink({ phone = false }: { phone?: boolean }) {
  if (!useGuestEnabled()) return null;
  return (
    <Link
      to="/guests"
      className={`kb-guests-link${phone ? " kb-guests-link--phone" : ""}`}
      data-testid="sessions-guests-link"
      title="Guests board: who holds a key, what it reached, and the stop button"
    >
      Guests
    </Link>
  );
}

export function GuestsNavRow({ onNavigate }: { onNavigate: () => void }) {
  if (!useGuestEnabled()) return null;
  return (
    <Link to="/guests" className="kb-navlist__row" data-testid="navlist-guests" onClick={onNavigate}>
      <span className="kb-navlist__glyph" aria-hidden="true">
        <Icon.Lock />
      </span>
      <span className="kb-navlist__label">Guests</span>
    </Link>
  );
}
