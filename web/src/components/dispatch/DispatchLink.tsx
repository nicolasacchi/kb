// DISP14 — the ONE entry point to the Dispatch board from the sessions page
// head. Rendered only when `GET /api/dispatch` answers 200, so a daemon with
// `[dispatch]` off shows nothing and the page's DOM is unchanged.
// DISP31 — beside it a small chip with the number of acts waiting for the
// operator's tap (only when there are some), linking to the board narrowed to
// them. A phone gets the same chip at the touch size.

import { Link } from "react-router-dom";
import { useDispatchEnabled, usePendingCount } from "../../hooks/useDispatch";
import { useNowTick } from "../../hooks/useNowTick";
import { boardHref } from "../../lib/dispatchBoard";
import "../../styles/dispatch.css";

export function DispatchLink({ phone = false }: { phone?: boolean }) {
  const enabled = useDispatchEnabled();
  const now = useNowTick(15_000);
  const waiting = usePendingCount(enabled, now);
  if (!enabled) return null;
  return (
    <>
      <Link
        to="/dispatch"
        className={`kb-dispatch-link${phone ? " kb-dispatch-link--phone" : ""}`}
        data-testid="sessions-dispatch-link"
        title="Dispatch board: who told which session to do what"
      >
        Dispatch
      </Link>
      {waiting > 0 && (
        <Link
          to={boardHref({ pending: true })}
          className={`kb-dispatch-link kb-dispatch-link--pending${phone ? " kb-dispatch-link--phone" : ""}`}
          data-testid="dispatch-pending-chip"
          aria-label={`${waiting} dispatch ${waiting === 1 ? "act waits" : "acts wait"} for you`}
          title="Acts waiting for your tap"
        >
          <span className="kb-dispatch-link__n">{waiting}</span> waiting
        </Link>
      )}
    </>
  );
}

export default DispatchLink;
