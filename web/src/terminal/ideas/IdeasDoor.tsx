// The door to the Ideas page: in the header of the Terminals page, and on a phone a row of its More sheet.

import type { ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IDEAS_PATH } from "./ideas";
import { useIdeas } from "./useIdeas";
// The same door as To review beside it.
import "../review/reviewDoor.css";

/** How many nobody started. */
const useWaiting = (): number => (useIdeas().data?.ideas ?? []).filter((i) => i.state === "open").length;

export function IdeasDoor(): ReactElement {
  const n = useWaiting();
  return (
    <Link to={IDEAS_PATH} className="kb-reviewdoor" data-testid="hub-ideas" title="What was proposed for each project, to start with one press">
      {n > 0 ? `Ideas ${n}` : "Ideas"}
    </Link>
  );
}

export function IdeasItem({ leave }: { leave: (then: () => void) => void }): ReactElement {
  const navigate = useNavigate();
  const n = useWaiting();
  return (
    <button type="button" className="kb-hubsheet__item" data-testid="hub-ideas" onClick={() => leave(() => void navigate(IDEAS_PATH))}>
      <Icon.Bookmark aria-hidden="true" />
      <span>{n > 0 ? `Ideas (${n})` : "Ideas"}</span>
    </button>
  );
}
