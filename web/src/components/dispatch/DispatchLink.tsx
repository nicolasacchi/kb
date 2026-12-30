// DISP14 — the way to the Dispatch board from the Worklog, for a caller without
// terminals; the Terminals page has it behind "..." (terminal/hub/HubMore.tsx).
// Rendered only when `GET /api/dispatch` answers 200, so a daemon with
// `[dispatch]` off shows nothing.

import { Link } from "react-router-dom";
import { useDispatchEnabled } from "../../hooks/useDispatch";
import "../../styles/dispatch.css";

export function DispatchLink() {
  if (!useDispatchEnabled()) return null;
  return (
    <Link
      to="/dispatch"
      className="kb-dispatch-link"
      data-testid="sessions-dispatch-link"
      title="Dispatch board: who told which session to do what"
    >
      Dispatch
    </Link>
  );
}
