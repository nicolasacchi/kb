// What the Worklog's search field found, in the place of the groups. For a caller with terminals it is the very part
// of the Terminals page; for any other the same rows over the saved sessions, without a way to go on.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import { useFoundDoor } from "../../hooks/useFoundDoor";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { plural } from "../../lib/day";
import { plainMarkdown } from "../../lib/plainMarkdown";
import { foundWords } from "../../lib/sessionWays";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { timeAgo } from "../../lib/time";
import { busyPlaces } from "../../terminal/hub/elsewhere";
import { SEARCH_TEXT_MIN } from "../../api/termSearch";
import { MatchedLine, matchIn } from "../../terminal/hub/MatchedLine";
import { PastSearch, type PastState } from "../../terminal/hub/PastSearch";
import { useSwitchRows } from "../../terminal/hub/useSwitchRows";
import { FoundWays } from "../sessions/FoundWays";
import type { Found, SavedSession } from "./useWorklogSearch";
import "../../terminal/hub/hubSearch.css";

const HEADING = "Found in past conversations";

function WithTerminals({ state, text, entry }: { state: PastState; text: string; entry: string }): ReactElement {
  const rows = useSwitchRows();
  const { rows: live } = useLiveSessions();
  return <PastSearch state={state} text={text} entry={entry} rows={rows} busy={busyPlaces(live, rows.map((r) => r.term))} heading={HEADING} />;
}

function Saved({ s, text, entry }: { s: SavedSession; text: string; entry: string }): ReactElement {
  const door = useFoundDoor(text, entry);
  const line = plainMarkdown(s.summary ?? s.outcome ?? "");
  const began = timeAgo(s.started_at);
  return (
    <section className="kb-hubfind__term" data-testid="worklog-saved" data-session={s.session_id}>
      <h3 className="kb-hubfind__name">
        <Link className="kb-hubfind__door" dir="auto" {...door(sessionTurnUrl(s.session_id, null))}>
          {s.display_name}
        </Link>
      </h3>
      <p className="kb-hubfind__more">
        {[s.project ?? "", launchHarnessLabel(s.harness), began === "" ? "" : `began ${began}`, s.origin === undefined ? "" : foundWords(s)].filter((f) => f !== "").join(" · ")}
      </p>
      {line === "" ? null : (
        <p className="kb-hubfind__more" dir="auto">
          <MatchedLine line={line} at={matchIn(line, text)} />
        </p>
      )}
      <FoundWays ways={s.ways} hit={(t) => <MatchedLine line={t} at={matchIn(t, text)} />} door={door} />
    </section>
  );
}

/** `entry`: the entry of the history the answer is kept by, for the way back to it. */
export function WorklogFound({ found, text, admitted, entry }: { found: Found; text: string; admitted: boolean; entry: string }): ReactElement {
  if (found.k === "short") {
    return (
      <p className="kb-hubfind__note" role="status" data-testid="worklog-found-note">
        {`Type at least ${SEARCH_TEXT_MIN} characters.`}
      </p>
    );
  }
  if (found.k === "saved") {
    const n = found.sessions.length;
    return (
      <div className="kb-hubfind" data-testid="worklog-found">
        <h2 className="kb-hubfind__group">{HEADING}</h2>
        <p className="kb-hubfind__note" role="status" data-testid="worklog-found-note">
          {n === 0 ? "Nothing found in past conversations." : `Found in ${plural(n, "past conversation")}.`}
          {found.partial ? " Not finished: some could not be searched." : ""}
        </p>
        {found.sessions.map((s) => (
          <Saved key={`${s.kb}:${s.session_id}`} s={s} text={text} entry={entry} />
        ))}
      </div>
    );
  }
  return (
    <div className="kb-hubfind" data-testid="worklog-found">
      {admitted ? (
        <WithTerminals state={found} text={text} entry={entry} />
      ) : (
        <PastSearch state={found} text={text} entry={entry} rows={[]} busy={new Map()} heading={HEADING} />
      )}
    </div>
  );
}
