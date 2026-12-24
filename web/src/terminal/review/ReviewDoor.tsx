// The door to the To review page in the header of the Terminals page, with how many wait there. Always there: with
// nothing to review it has no number.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import type { HubRow } from "../hub/termHub";
import { REVIEW_PATH } from "./reviewModel";
import { useToReview } from "./useToReview";
import "./reviewDoor.css";

export function ReviewDoor({ rows }: { rows: readonly HubRow[] }): ReactElement {
  const n = useToReview(rows).length;
  return (
    <Link to={REVIEW_PATH} className="kb-reviewdoor" data-testid="hub-review" title="Read what finished and answer it on one page">
      To review
      {n > 0 ? (
        <>
          {" "}
          <span className="kb-reviewdoor__n" data-testid="hub-review-count">
            {n}
          </span>
        </>
      ) : null}
    </Link>
  );
}
