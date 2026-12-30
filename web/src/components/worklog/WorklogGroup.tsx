// One project of the Worklog: its name and sums, its conversations as rows, and in closed lines what was written
// down, the commits (one day only) and the short runs. A closed line has nothing in it until it is opened.

import { useMemo, useState, type ReactElement, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { tellApart } from "@kb/ui/tellApart";
import type { ChangesProject, ChangesSession } from "../../api/changes";
import type { UsageProjectRow } from "../../api/generated/UsageProjectRow";
import { useRowRoving, type RowSelectors } from "../../hooks/useRowRoving";
import { artifactHref } from "../../lib/artifactHref";
import {
  closingWords,
  commitLines,
  groupSums,
  moreConversations,
  planWords,
  plural,
  rowFacts,
  rowTime,
  shortWords,
  writtenWords,
  type DayKey,
} from "../../lib/day";
import { wayFact } from "../../lib/sessionWays";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { ContinueInTerminal } from "../ContinueInTerminal";
import { RowMenu } from "./RowMenu";
import { WorklogRows } from "./WorklogFamily";
import "../../styles/terminalsHub.css";
import "../../styles/terminalsHubPhone.css";
import "../../terminal/hub/hubActions.css";

/** Every row of the page, the short runs that are shown too. */
export const ANY_ROW: RowSelectors = { row: ".kb-wlog__item", target: ".kb-wlog__row" };
/** The rows of the groups: the short runs have a Tab stop of their own. */
export const GROUP_ROW: RowSelectors = { row: ".kb-wlog__item:not([data-short])", target: ".kb-wlog__item:not([data-short]) > .kb-wlog__row" };
const SHORT_ROW: RowSelectors = { row: ".kb-wlog__item[data-short]", target: ".kb-wlog__item[data-short] > .kb-wlog__row" };

export interface RowPlace {
  today: DayKey;
  /** The address of this page, for the way back from a session. */
  from: string;
  /** A caller of the terminal tier: only there does a row name its terminal. */
  admitted: boolean;
  phone: boolean;
}

/** `family`: it stands under the row of its conversation, so where they part is enough. */
function Row({ s, apart, stop, place, short = false, family = false }: { s: ChangesSession; apart: string | null; stop: boolean; place: RowPlace; short?: boolean; family?: boolean }): ReactElement {
  const closing = closingWords(s);
  const tab = stop ? 0 : -1;
  return (
    <li className="kb-wlog__item" data-testid="worklog-item" data-session-id={s.session_id} data-short={short ? "" : undefined}>
      <Link
        className="kb-wlog__row"
        to={sessionTurnUrl(s.session_id, null)}
        state={{ from: place.from }}
        tabIndex={tab}
        data-testid="worklog-row"
      >
        <span className="kb-wlog__name" dir="auto">
          {s.display_name}
          {apart === null ? null : <span className="kb-wlog__apart"> ({apart})</span>}
        </span>
        {closing === "" ? null : (
          <span className="kb-wlog__last" dir="auto">
            {closing}
          </span>
        )}
        <span className="kb-wlog__facts">{[...rowFacts(s, place.today), wayFact(s, family)].filter((f) => f !== null).join(" · ")}</span>
      </Link>
      <ContinueInTerminal
        session={{ session_id: s.session_id, segment_of: s.conversation }}
        known={place.admitted ? s.term : undefined}
        className="kb-wlog__go"
        tabIndex={tab}
      />
      <RowMenu sid={s.session_id} title={s.display_name} tabIndex={tab} />
    </li>
  );
}

/** What sets each row apart from one with the same name. */
function apartOf(sessions: readonly ChangesSession[], today: DayKey): (string | null)[] {
  return tellApart(
    sessions.map((s) => ({
      name: s.display_name,
      hints: [s.worktree, launchHarnessLabel(s.harness), rowTime(s, today), s.session_id.slice(-6)],
    })),
  );
}

function ClosedLine({ title, hint, testId, phone, children }: { title: string; hint?: string; testId: string; phone: boolean; children: () => ReactNode }): ReactElement {
  const [open, setOpen] = useState(false);
  return (
    <details className="kb-hub__ended" data-testid={testId} open={open}>
      <summary
        onClick={(e) => {
          // React holds `open`, so the browser must not turn it as well. Enter and Space arrive here as a click.
          e.preventDefault();
          setOpen(!open);
        }}
      >
        {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
        <span>{title}</span>
      </summary>
      {open ? (
        <>
          {hint === undefined ? null : <p className="kb-hub__note">{hint}</p>}
          {children()}
        </>
      ) : null}
    </details>
  );
}

function ShortRuns({ sessions, more, place }: { sessions: readonly ChangesSession[]; more: number; place: RowPlace }): ReactElement {
  const { stop, listProps } = useRowRoving(useMemo(() => sessions.map((s) => s.session_id), [sessions]), SHORT_ROW);
  const apart = apartOf(sessions, place.today);
  return (
    <ul className="kb-wlog__list" {...listProps}>
      {sessions.map((s, i) => (
        <Row key={`${s.kb}:${s.session_id}`} s={s} apart={apart[i]} stop={s.session_id === stop} place={place} short />
      ))}
      {more > 0 ? <li className="kb-wlog__quiet">{more} more</li> : null}
    </ul>
  );
}

export interface WorklogGroupProps {
  p: ChangesProject;
  /** This page with only this project; null for the work of no project. */
  href: string | null;
  /** This project day by day; null where one day is shown. */
  byDay: string | null;
  /** What the project used of the plan; absent where it is not shown. */
  plan?: UsageProjectRow;
  /** One day is shown: the titles of its commits have a line. */
  commits: boolean;
  /** The session the page's Tab stop is on. */
  stop: string | null;
  place: RowPlace;
}

export function WorklogGroup({ p, href, byDay, plan, commits, stop, place }: WorklogGroupProps): ReactElement {
  const { today, phone } = place;
  const apart = useMemo(() => {
    const words = apartOf(p.sessions, today);
    return new Map(p.sessions.map((s, i) => [s, words[i]]));
  }, [p.sessions, today]);
  const sums = [groupSums(p), plan === undefined ? "" : planWords(plan)].filter((w) => w !== "").join(" · ");
  const more = moreConversations(p);
  const written = p.written;
  const titles = commits ? commitLines(p) : null;
  const short = p.short_runs;
  return (
    <section className="kb-wlog__group" aria-label={p.label} data-testid="worklog-group" data-project={p.project}>
      <div className="kb-wlog__head">
        <h2 className="kb-wlog__h2" dir="auto">
          {href === null ? p.label : <Link to={href}>{p.label}</Link>}
        </h2>
        <span className="kb-wlog__sums">{sums}</span>
      </div>
      {p.sessions.length === 0 ? null : (
        <ul className="kb-wlog__list">
          <WorklogRows
            rows={p.sessions}
            stop={stop}
            time={(s) => rowTime(s, today)}
            row={(s, here, family) => (
              <Row key={`${s.kb}:${s.session_id}`} s={s} apart={apart.get(s) ?? null} stop={here} place={place} family={family} />
            )}
          />
        </ul>
      )}
      {more === null ? null : (
        <p className="kb-wlog__quiet" data-testid="worklog-more">
          {more}.{" "}
          {byDay === null ? null : (
            <Link to={byDay} data-testid="worklog-by-day">
              Show day by day
            </Link>
          )}
        </p>
      )}
      {written === undefined || writtenWords(written) === "" ? null : (
        <ClosedLine title={writtenWords(written)} testId="worklog-written" phone={phone}>
          {() => {
            const rest = written.memories + written.documents - written.items.length;
            return (
              <ul className="kb-wlog__lines">
                {written.items.map((i) => (
                  <li key={`${i.kb}:${i.id}`}>
                    <Link to={artifactHref(i.kb, i.source_relative)} dir="auto">
                      {i.title}
                    </Link>
                  </li>
                ))}
                {rest > 0 ? <li className="kb-wlog__quiet">{rest} more</li> : null}
              </ul>
            );
          }}
        </ClosedLine>
      )}
      {titles === null || p.commit_count === 0 ? null : (
        <ClosedLine title={plural(p.commit_count, "commit")} testId="worklog-commits" phone={phone}>
          {() => (
            <ul className="kb-wlog__lines">
              {titles.lines.map((c, i) => (
                <li key={`${c.sha ?? ""}:${i}`}>
                  {c.sha === null ? null : <code>{c.sha.slice(0, 7)}</code>}
                  <span dir="auto">{c.subject}</span>
                  <span className="kb-wlog__quiet" dir="auto">
                    {c.session.display_name}
                  </span>
                </li>
              ))}
              {titles.more > 0 ? <li className="kb-wlog__quiet">{plural(titles.more, titles.lines.length > 0 ? "more commit" : "commit")} not listed</li> : null}
              {titles.short > 0 ? <li className="kb-wlog__quiet">{plural(titles.short, "commit")} of the short runs, each on its session's page</li> : null}
            </ul>
          )}
        </ClosedLine>
      )}
      {short === undefined || short.total === 0 ? null : (
        <ClosedLine
          title={p.sessions.length > 0 ? `and ${shortWords(short)}` : shortWords(short)}
          hint="Sessions with one request only, often started by another agent."
          testId="worklog-short"
          phone={phone}
        >
          {() => <ShortRuns sessions={short.sessions} more={short.total - short.sessions.length} place={place} />}
        </ClosedLine>
      )}
    </section>
  );
}
