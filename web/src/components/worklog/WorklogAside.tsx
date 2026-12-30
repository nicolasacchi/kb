// What the Worklog says of now, on the line of the search field (on a phone the line for a
// caller with terminals stands beside the name of the page). The page is about the past: for a caller with
// terminals it is one line that leads to them, only while something runs. A caller without them has no other page that
// says what runs and what waits, so for that one the list itself is on this page (`ElsewhereGroup`), with the ways to
// the boards and to Dispatch. Every figure is of a read the app has already made.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useNavState } from "../../hooks/useNavState";
import { DispatchLink } from "../dispatch/DispatchLink";
import { isEndedRow } from "../../terminal/hub/hubActions";
import { HubAsks } from "../../terminal/hub/HubMore";
import { elsewhereRows } from "../../terminal/hub/elsewhere";
import { buildHubUrl } from "../../terminal/hub/termHub";
import { useSwitchRows } from "../../terminal/hub/useSwitchRows";

/** "2 running now, 1 needs you"; empty when there is nothing to say. */
export function nowWords(running: number, needs: number): string {
  return [running > 0 ? `${running} running now` : "", needs > 0 ? `${needs} ${needs === 1 ? "needs" : "need"} you` : ""].filter((w) => w !== "").join(", ");
}

/** A helper inside a terminal is not one more that runs; one that asks for something is one more that needs you. */
export function RunningLine(): ReactElement | null {
  const rows = useSwitchRows();
  const { rows: live } = useLiveSessions();
  const needs = useNavState().blockedTerms;
  const running = rows.filter((r) => !isEndedRow(r)).length + elsewhereRows(live, rows.map((r) => r.term)).length;
  const words = nowWords(running, needs);
  if (words === "") return null;
  return (
    <Link className="kb-wlog__now" to={buildHubUrl({})} data-testid="worklog-now">
      {words}
    </Link>
  );
}

/** For a caller without terminals. */
export function BoardsLine(): ReactElement {
  return (
    <div className="kb-wlog__boards" data-testid="worklog-boards">
      <Link className="kb-wlog__now" to="/slates">
        Boards
      </Link>
      <DispatchLink />
      <HubAsks />
    </div>
  );
}
