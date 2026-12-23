// GSPA2 — the thin "Guest drops" section of /inbox: how many drops wait, and a link to the board. Present only
// when the tier is on AND something is pending. It shows a number and nothing a guest wrote (no title, no text):
// the decision is made on the board, where the text is shown. With the tier off nothing is rendered and nothing
// is requested: the read lives in the inner part, which is mounted only when `/api/identity` says the tier is on.

import { Link } from "react-router-dom";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useGuestPendingCount } from "../../hooks/useGuestDrops";
import { dropsWaitText } from "../../lib/guestBoard";
import "../../styles/guests.css";

function Section() {
  const n = useGuestPendingCount(true);
  if (n === null || n <= 0) return null;
  return (
    <section className="kb-guests-inbox" aria-labelledby="kb-guests-inbox-h" data-testid="inbox-guest-drops">
      <h2 id="kb-guests-inbox-h" className="kb-guests-inbox__title">
        Guest drops <span className="kb-guests-inbox__count">{n}</span>
      </h2>
      <p className="kb-guests-inbox__line">
        {dropsWaitText(n)}.{" "}
        <Link to="/guests" className="kb-guests-inbox__link" data-testid="inbox-guest-drops-link">
          Decide on the Guests board
        </Link>
      </p>
    </section>
  );
}

export function GuestDropsInbox() {
  if (useIdentity()?.guest?.enabled !== true) return null;
  return <Section />;
}

export default GuestDropsInbox;
