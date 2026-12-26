// The door to the Day page in the header of the Terminals page.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
// The same door as To review beside it.
import "../../terminal/review/reviewDoor.css";
import "./dayDoor.css";

export function DayDoor(): ReactElement {
  return (
    <Link to="/day" className="kb-reviewdoor kb-daydoor" data-testid="hub-day" title="What happened today, project by project">
      Day
    </Link>
  );
}
