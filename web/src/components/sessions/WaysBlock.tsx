// WAYS-SEEN - the sessions that belong with this one, on its page: where it came from, what came from it, what it
// shares with them. One block for all of it. What is long is closed: more than five sessions, the side questions,
// the names of the files.

import { useState, type ReactElement } from "react";
import type { SessionWay } from "../../api/generated/SessionWay";
import type { SummaryLane } from "../../api/sessions";
import { BOTH_NOTE, bothWords, madeBy, originWords, sharedWords, wayEnd, wayName, wayWords, WAYS_SHOWN } from "../../lib/sessionWays";
import { useWayDoor, WayLink } from "./WaysLine";
import "./ways.css";

export type WaysOf = Pick<SummaryLane, "harness" | "origin" | "ways" | "shared" | "changed_in_both">;

export const hasWays = (of: WaysOf): boolean => of.origin !== undefined || (of.ways ?? []).length > 0;

/** The other sessions of a page, where it came from first. A side question is none of them. */
export function otherWays(of: WaysOf): { way: SessionWay; origin: boolean }[] {
  const ways = (of.ways ?? []).filter((w) => w.kind !== "question").map((way) => ({ way, origin: false }));
  return of.origin === undefined ? ways : [{ way: of.origin, origin: true }, ...ways];
}

/** A session in the list: its name leads to it, and beside it how the two belong together. */
export const otherWords = (way: SessionWay, origin: boolean): string =>
  // Of two that only begin the same, none came from the other.
  !origin || way.kind === "same" ? wayWords(way) : way.kind === "back" ? "the earlier way" : "where it came from";

const lower = (s: string): string => s.charAt(0).toLowerCase() + s.slice(1);

function Other({ way, origin }: { way: SessionWay; origin: boolean }): ReactElement {
  const door = useWayDoor(way);
  const name = way.title?.trim() || (way.captured ? "A session without a name" : "A new session");
  return (
    <li className="kb-ways__item" data-testid="ways-item" data-end={wayEnd(way)}>
      {door === null ? (
        <span dir="auto">{name}</span>
      ) : (
        <WayLink door={door} className="kb-ways__open" testId="ways-session">
          <span dir="auto">{name}</span>
        </WayLink>
      )}
      <span className="kb-ways__quiet">{otherWords(way, origin)}</span>
    </li>
  );
}

function Closed({ title, testId, children }: { title: string; testId: string; children: ReactElement }): ReactElement {
  return (
    <details className="kb-ways__more" data-testid={testId}>
      <summary>{title}</summary>
      {children}
    </details>
  );
}

export function WaysBlock({ of, nowMs }: { of: WaysOf; nowMs: number }): ReactElement | null {
  const [all, setAll] = useState(false);
  if (!hasWays(of)) return null;
  const { origin, shared } = of;
  const others = otherWays(of);
  const questions = (of.ways ?? []).filter((w) => w.kind === "question");
  const both = of.changed_in_both ?? [];
  const rest = others.length - WAYS_SHOWN;
  const by = origin === undefined ? null : madeBy(origin, of.harness, nowMs);
  return (
    <div className="kb-ways" data-testid="ways-block">
      {origin === undefined ? null : (
        <p className="kb-ways__this" data-testid="ways-this">
          <span dir="auto">This one: {lower(originWords(origin))}.</span>
          {by === null ? null : ` ${by}`}
        </p>
      )}
      {others.length === 0 ? null : (
        <ul className="kb-ways__list">
          {(all ? others : others.slice(0, WAYS_SHOWN)).map((o, i) => (
            <Other key={`${o.way.session_id ?? o.way.term ?? ""}:${i}`} way={o.way} origin={o.origin} />
          ))}
        </ul>
      )}
      {rest > 0 && !all ? (
        <button type="button" className="kb-ways__btn" data-testid="ways-rest" onClick={() => setAll(true)}>
          and {rest} more
        </button>
      ) : null}
      {questions.length === 0 ? null : (
        <Closed title={questions.length === 1 ? "1 side question" : `${questions.length} side questions`} testId="ways-questions">
          <ul className="kb-ways__list">
            {questions.map((w, i) => (
              <Other key={`${w.session_id ?? w.term ?? ""}:${i}`} way={w} origin={false} />
            ))}
          </ul>
        </Closed>
      )}
      {shared === undefined ? null : (
        <p className="kb-ways__quiet" data-testid="ways-shared" dir="auto">
          {sharedWords(shared)}
        </p>
      )}
      {both.length === 0 ? null : (
        <Closed title={bothWords(both.length)} testId="ways-both">
          <>
            <ul className="kb-ways__files">
              {both.map((f) => (
                <li key={f}>
                  <code>{f}</code>
                </li>
              ))}
            </ul>
            <p className="kb-ways__quiet">{BOTH_NOTE}</p>
          </>
        </Closed>
      )}
    </div>
  );
}

/** The other sessions as a phone's More lists them: the first five, each with a name and how it belongs here. */
export function wayRows(of: WaysOf): { key: string; label: string; caption: string; href: string }[] {
  return otherWays(of)
    .filter(({ way }) => way.captured && way.session_id !== undefined)
    .slice(0, WAYS_SHOWN)
    .map(({ way, origin }) => ({
      key: way.session_id ?? "",
      label: wayName(way)?.slice(1, -1) ?? "A session without a name",
      caption: otherWords(way, origin),
      href: `/sessions/${encodeURIComponent(way.session_id ?? "")}`,
    }));
}
