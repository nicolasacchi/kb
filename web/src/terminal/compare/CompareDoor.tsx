// The ways to the page that compares the answers (`ComparePage.tsx`): after a message was sent to several terminals,
// and from the Terminals page for the last question that was. Nothing where there is nothing to compare.

import type { ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { compareUrl } from "./compareUrl";
import { MAX_COLUMNS, useLastQuestion } from "./lastQuestion";
// The same door as To review beside it.
import "../review/reviewDoor.css";

/** Beside what came of a message. `ids`: the terminals that took it. */
export function CompareLink({ ids }: { ids: readonly string[] }): ReactElement | null {
  if (ids.length < 2) return null;
  return (
    <Link className="kb-many__btn kb-many__compare" data-testid="many-compare" to={compareUrl(ids)} title="See the answers next to each other as they come in">
      {ids.length > MAX_COLUMNS ? `Compare the first ${MAX_COLUMNS} answers` : "Compare answers"}
    </Link>
  );
}

function useLastUrl(): string | null {
  const q = useLastQuestion();
  return q === null ? null : compareUrl(q.columns);
}

/** The desktop header's. */
export function CompareDoor(): ReactElement | null {
  const url = useLastUrl();
  if (url === null) return null;
  return (
    <Link to={url} className="kb-reviewdoor" data-testid="hub-compare" title="The answers to the last question you sent to several terminals">
      Compare
    </Link>
  );
}

/** The phone's: a row of the header's More sheet. `leave` closes the sheet, then goes. */
export function CompareItem({ leave }: { leave: (then: () => void) => void }): ReactElement | null {
  const url = useLastUrl();
  return url === null ? null : <Item url={url} leave={leave} />;
}

function Item({ url, leave }: { url: string; leave: (then: () => void) => void }): ReactElement {
  const navigate = useNavigate();
  return (
    <button type="button" className="kb-hubsheet__item" data-testid="hub-compare" onClick={() => leave(() => void navigate(url))}>
      <Icon.SplitView aria-hidden="true" />
      <span>Compare the last answers</span>
    </button>
  );
}
