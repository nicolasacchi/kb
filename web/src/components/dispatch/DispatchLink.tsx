// DISP14 — the ONE entry point to the Dispatch board from the sessions page
// head. Rendered only when `GET /api/dispatch` answers 200, so a daemon with
// `[dispatch]` off shows nothing and the page's DOM is unchanged.

import { Link } from "react-router-dom";
import { useDispatchEnabled } from "../../hooks/useDispatch";
import "../../styles/dispatch.css";

export function DispatchLink({ phone = false }: { phone?: boolean }) {
  const enabled = useDispatchEnabled();
  if (!enabled) return null;
  return (
    <Link
      to="/dispatch"
      className={`kb-dispatch-link${phone ? " kb-dispatch-link--phone" : ""}`}
      data-testid="sessions-dispatch-link"
      title="Dispatch board: who told which session to do what"
    >
      Dispatch
    </Link>
  );
}

export default DispatchLink;
