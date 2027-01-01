// WINDOWS: what a window of one project or group says of the terminals it does not list, in a place of its own under
// the column: no row moves for it. At most two lines: who waits elsewhere, and that the open terminal is one of them.
// The Terminals page has no column and shows the first line under its filters.

import type { MouseEvent, ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { needWord } from "../needs/needsYou";
import { useBesideId } from "../split/splitPage";
import { openElsewhere } from "../switcher/elsewhereSignal";
import { opensHere } from "./railModel";
import { elsewhereNeeds, outsideRows } from "./scope";
import { placeOf } from "./scopeChoices";
import { useScope } from "./scopeHere";
import { buildHubUrl, type HubRow } from "./termHub";
import { useChooseScope } from "./useChooseScope";
import { useScopeFacts } from "./useScopeFacts";
import "../../styles/scope.css";

/** Who needs the operator and is not of this window; nothing when nobody does. It opens the list of terminals there. */
export function ElsewhereLine({ outside, onPage }: { outside: readonly HubRow[]; onPage: readonly (string | null)[] }): ReactElement | null {
  const { snoozed } = useLiveSessions();
  const n = elsewhereNeeds(outside, snoozed, onPage).length;
  if (n === 0) return null;
  const text = `Elsewhere: ${n} ${needWord(n)}`;
  return (
    <button
      type="button"
      className="kb-scope__elsewhere"
      data-testid="elsewhere-line"
      aria-label={text}
      title={text}
      // The keyboard stays where it is, and goes back there when the list closes.
      onMouseDown={(e) => e.preventDefault()}
      onClick={openElsewhere}
    >
      <Icon.Warn aria-hidden="true" width={14} height={14} />
      <span className="kb-scope__long">{text}</span>
      <span className="kb-scope__short">{n}</span>
    </button>
  );
}

/** `currentId`: the active terminal of the page. Nothing in a window of everything. */
export function ColumnFoot({ rows, inside, currentId }: { rows: HubRow[]; inside: readonly HubRow[]; currentId: string | null }): ReactElement | null {
  const scope = useScope();
  const beside = useBesideId();
  const { name } = useScopeFacts(scope, inside);
  const choose = useChooseScope(rows, currentId);
  if (scope === null) return null;
  const visitor = inside.some((r) => r.term.id === currentId) ? undefined : rows.find((r) => r.term.id === currentId);
  const place = visitor === undefined ? null : placeOf(visitor);
  const show = (e: MouseEvent): void => {
    if (place === null || !opensHere(e)) return;
    e.preventDefault();
    choose(place.scope);
  };
  return (
    <div className="kb-scope__foot" data-testid="column-foot">
      <ElsewhereLine outside={outsideRows(rows, inside)} onPage={[currentId, beside]} />
      {visitor === undefined ? null : (
        <p className="kb-scope__visitor" data-testid="visitor-line">
          <span className="kb-scope__long">{name === null ? "Open here, not in this window" : `Open here, not in ${name}`}</span>{" "}
          {/* The link goes with its line: a press leaves the keyboard in the terminal. */}
          {place === null ? null : (
            <Link to={buildHubUrl({ scope: place.scope, id: currentId })} onMouseDown={(e) => e.preventDefault()} onClick={show} aria-label={`Show ${place.name}`} title={`Show ${place.name}`}>
              Show <span dir="auto">{place.name}</span>
            </Link>
          )}
        </p>
      )}
    </div>
  );
}
