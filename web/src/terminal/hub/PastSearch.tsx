// SEARCH - the conversations of the past that hold the text, also when their terminal is long gone: the
// second group under the search field of the Terminals page, and what the Worklog's field finds. The page
// asks, this shows what came of it.
//
// A line leads to its turn on the session's page, a helper's line to the helper's own page when it has one, else to the
// message on the page of its conversation. The arrow back of those pages leads here again. "Go on" is the one way there is to go on with a session
// (HUBHOST): a link to the launcher of the Terminals page with the session in it, whatever its tool; nothing starts
// before the operator confirms there. A conversation that runs in a terminal now has a link to that one
// instead, and one that runs elsewhere says so. Like the terminals' lines, all of it is somebody's content: text nodes, in this page only.

import { useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import type { TermSearchPastLine } from "../../api/generated/TermSearchPastLine";
import type { TermSearchPastReply } from "../../api/generated/TermSearchPastReply";
import type { TermSearchPastSession } from "../../api/generated/TermSearchPastSession";
import { useFoundDoor, type FoundDoor } from "../../hooks/useFoundDoor";
import type { Said } from "../../lib/foundPlace";
import { runFact, runsText } from "../../lib/foundRuns";
import { foundLineUrl, sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { foundWords } from "../../lib/sessionWays";
import { timeAgo } from "../../lib/time";
import { DriveError } from "../phone/driveApi";
import { busyLabel, type BusyPlace } from "./elsewhere";
import { isEndedRow } from "./hubActions";
import { resumeRefusal } from "./launchResume";
import { MatchedLine, matchIn } from "./MatchedLine";
import { buildHubUrl, FROM_HUB_STATE, type HubFilter, type HubRow } from "./termHub";

export type PastState =
  | { k: "idle" }
  | { k: "running" }
  | { k: "stopped" }
  | { k: "failed"; why: string }
  | { k: "done"; reply: TermSearchPastReply };

/** Why the past conversations gave no answer, in words. */
export function pastFailure(err: unknown): string {
  if (err instanceof DriveError && err.status === 404) {
    return "This kb cannot search past conversations yet. Update it on the host.";
  }
  return "The search in past conversations did not work. Try again.";
}

const conversations = (n: number): string => (n === 1 ? "1 past conversation" : `${n} past conversations`);

/** Runs that worked by themselves. A daemon of before does not tell them apart. */
const runsOf = (reply: TermSearchPastReply): readonly TermSearchPastSession[] => reply.runs ?? [];

/** The one line under the group's heading. */
function note(state: PastState): string {
  switch (state.k) {
    case "idle":
      return "";
    case "running":
      return "Searching past conversations…";
    case "stopped":
      return "The search in past conversations stopped when you left this page. Search again.";
    case "failed":
      return state.why;
    case "done": {
      const { sessions, more, partial } = state.reply;
      const unread = sessions.filter((s) => s.lines.length === 0 && !s.by_name).length;
      const found = sessions.length - unread;
      const none = runsOf(state.reply).some((r) => r.lines.length > 0) ? "Found only in runs that worked by themselves." : "Nothing found in past conversations.";
      const said = [found === 0 ? none : `Found in ${conversations(found)}.`];
      if (unread > 0) said.push(`Not finished: ${conversations(unread)} not read in time.`);
      else if (partial) said.push("Not finished: some could not be searched.");
      if (more) said.push("There may be more: only the best matches were read.");
      return said.join(" ");
    }
  }
}

const WHO: Readonly<Record<TermSearchPastLine["role"], string>> = {
  user: "you",
  assistant: "agent",
  brief: "brief",
  helper: "helper",
  kb: "kb",
  tool: "tool",
};

function Conversation({
  session: s,
  text,
  rows,
  filter,
  another = false,
  where,
  door,
}: {
  session: TermSearchPastSession;
  text: string;
  rows: readonly HubRow[];
  filter?: HubFilter;
  /** Of the conversation right above it: another session of it. */
  another?: boolean;
  /** It runs now, in no terminal of its own. */
  where: BusyPlace | undefined;
  door: (href: string, said?: Omit<Said, "words">) => FoundDoor;
}): ReactElement {
  // The list can know better than the answer: a terminal that ended since, or one that opened.
  const row = rows.find((r) => !isEndedRow(r) && (r.term.id === s.open_term || r.term.session_id === s.session_id));
  const open = row?.term.id ?? (rows.some((r) => r.term.id === s.open_term) ? null : s.open_term);
  const ended = timeAgo(s.ended_unix);
  let act: ReactElement | null = null;
  if (open !== null) {
    act = (
      <Link className="kb-hubfind__act" data-testid="hub-past-open" to={buildHubUrl({ id: open })} state={FROM_HUB_STATE}>
        <span dir="auto">Open in {row?.title ?? open}</span>
      </Link>
    );
  } else if (where !== undefined) {
    act = (
      <span className="kb-hubfind__more" data-testid="running-elsewhere">
        {busyLabel(where)}
      </span>
    );
  } else if (resumeRefusal(s) === null) {
    act = (
      <Link
        className="kb-hubfind__act"
        data-testid="hub-past-resume"
        to={buildHubUrl({ filter, launch: true, resume: s.session_id })}
        aria-label={`Go on with ${s.title}`}
        title="Opens the launcher with this session. Nothing starts until you confirm."
      >
        Go on
      </Link>
    );
  }
  return (
    <section className="kb-hubfind__term" data-testid="hub-past-session" data-session={s.session_id}>
      <div className="kb-hubfind__past">
        <h3 className="kb-hubfind__name">
          <Link className="kb-hubfind__door" data-testid="hub-past-title" dir="auto" {...door(sessionTurnUrl(s.session_id, null))}>
            {s.title}
          </Link>
        </h3>
        {act}
      </div>
      <p className="kb-hubfind__more" data-testid="hub-past-facts">
        {[
          another ? "" : (s.project ?? ""),
          launchHarnessLabel(s.harness),
          another || s.origin !== undefined ? foundWords(s) : "",
          runFact(s) ?? "",
        ].filter((f) => f !== "").join(" · ")}
        {open !== null || where !== undefined || ended === "" ? null : (
          <>
            {" · "}
            <time dateTime={new Date(s.ended_unix * 1000).toISOString()} title={new Date(s.ended_unix * 1000).toLocaleString()}>
              ended {ended}
            </time>
          </>
        )}
      </p>
      {s.lines.length === 0 ? (
        <p className="kb-hubfind__more">{s.by_name ? "You gave it this name." : "Not read in time. It may hold the text."}</p>
      ) : (
        <ul className="kb-hubfind__hits">
          {s.lines.map((l, i) => (
            <li key={i}>
              <Link className="kb-hubfind__hit" data-testid="hub-past-line" {...door(foundLineUrl(s.session_id, l), { line: l.text, helper: l.helper })}>
                <MatchedLine line={l.text} at={matchIn(l.text, text)} />{" "}
                <span className="kb-hubfind__at">
                  {l.left_behind ? `${WHO[l.role]} · left behind` : WHO[l.role]}
                </span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

export function PastSearch({
  state,
  text,
  rows,
  busy,
  filter,
  heading = "Past conversations",
  entry,
}: {
  state: PastState;
  text: string;
  rows: readonly HubRow[];
  busy: ReadonlyMap<string, BusyPlace>;
  /** The filter the launcher keeps when it opens over the page. Absent where there is none. */
  filter?: HubFilter;
  heading?: string;
  /** The page keeps its answer by this entry of the browser's history. */
  entry?: string;
}): ReactElement {
  const door = useFoundDoor(text, entry);
  // The runs are closed again with every new answer, and open when there is nothing else to show.
  const reply = state.k === "done" ? state.reply : null;
  const [turned, setTurned] = useState<{ of: TermSearchPastReply; open: boolean } | null>(null);
  const runs = reply === null ? [] : runsOf(reply);
  const open = turned !== null && turned.of === reply ? turned.open : reply?.sessions.length === 0;
  // The other ways of a conversation stand right under it.
  const row = (s: TermSearchPastSession) =>
    [s, ...(s.ways ?? [])].map((w) => (
      <Conversation key={w.session_id} session={w} text={text} rows={rows} filter={filter} where={busy.get(w.session_id)} door={door} another={w !== s} />
    ));
  return (
    <>
      {state.k === "idle" ? null : <h2 className="kb-hubfind__group">{heading}</h2>}
      <p className="kb-hubfind__note" role="status" data-testid="hub-past-note">
        {note(state)}
      </p>
      {reply?.sessions.flatMap(row)}
      {reply !== null && runs.length > 0 ? (
        <p className="kb-hubfind__more">
          <button
            type="button"
            className="kb-hubfind__act"
            data-testid="hub-past-runs"
            aria-expanded={open}
            onClick={() => setTurned({ of: reply, open: !open })}
          >
            {runsText(runs.length)}
          </button>
        </p>
      ) : null}
      {open ? runs.flatMap(row) : null}
    </>
  );
}
