// GSPA1 — the activity feed: two feeds behind one segment, Calls (the access
// log) and Decisions (the acts ledger), newest first, under day headings. A
// row is plain text. A guest's query is QUOTED PLAIN TEXT through `GuestText`;
// the feed never refetches a loaded page by itself: "N newer in the log" is a
// control the reader taps, "Older" loads the next page by cursor.

import { useMemo, useState, type ReactNode } from "react";
import type { GuestAccessRow, GuestActRow, GuestGrant } from "../../api/guest";
import { useGuestFeed, type GuestFeedParams } from "../../hooks/useGuest";
import { dayBucket, dayHeading, formatHistoryTime, relativeAge } from "../../lib/time";
import {
  ACT_KINDS,
  actSentence,
  bytesText,
  CALL_VERBS,
  callTarget,
  collapseCalls,
  dateText,
  isRefusal,
  newerCount,
  notKeptText,
  statusText,
} from "../../lib/guestBoard";
import { displayName } from "../../terminal/files/displayName";
import { GuestText } from "./GuestText";

export interface ActivityProps {
  grants: readonly GuestGrant[];
  /** The overview's head sequence numbers, for the "N newer" count. */
  headSeq: { acts: number | null; access: number | null };
  now: number;
}

type View = "calls" | "decisions";

function dayGroups<T extends { at: number }>(items: readonly T[]): { day: string; items: T[] }[] {
  const out: { day: string; items: T[] }[] = [];
  for (const it of items) {
    const day = dayBucket(it.at);
    const last = out[out.length - 1];
    if (last && last.day === day) last.items.push(it);
    else out.push({ day, items: [it] });
  }
  return out;
}

function CallRowView({
  row,
  count,
  bytes,
  labelOf,
  now,
}: {
  row: GuestAccessRow;
  count: number;
  bytes: number;
  labelOf: (id: string) => string;
  now: number;
}) {
  const target = callTarget(row);
  let what: ReactNode;
  if (row.verb === "search") {
    what = (
      <>
        search{" "}
        {row.q !== undefined ? <GuestText text={row.q} /> : <span className="kb-guests__quiet">{notKeptText(row.q_len)}</span>}
        {target !== "" && <> in {target}</>}
        {row.hits !== undefined && <>, {row.hits} {row.hits === 1 ? "hit" : "hits"}</>}
      </>
    );
  } else {
    what = (
      <>
        {row.verb}
        {count > 1 && <> {count} times</>}
        {target !== "" && <> {target}</>}
      </>
    );
  }
  return (
    <li
      className={`kb-guests__row${isRefusal(row) ? " is-refused" : ""}`}
      data-testid="guests-call"
      data-seq={row.seq}
      data-count={count}
    >
      <time className="kb-guests__time" dateTime={new Date(row.at * 1000).toISOString()}>
        {formatHistoryTime(row.at, "hhmm-only")}
      </time>
      <span className="kb-guests__who">{displayName(labelOf(row.grant))}</span>
      <span className="kb-guests__what">{what}</span>
      <span className={`kb-guests__status${isRefusal(row) ? " is-refused" : ""}`}>{statusText(row)}</span>
      <span className="kb-guests__size">{bytesText(bytes)}</span>
      <span className="kb-guests__age">{relativeAge(row.at, now)}</span>
    </li>
  );
}

function ActRowView({ row, labelOf, now }: { row: GuestActRow; labelOf: (id: string) => string; now: number }) {
  return (
    <li className="kb-guests__row" data-testid="guests-act" data-seq={row.seq}>
      <time className="kb-guests__time" dateTime={new Date(row.at * 1000).toISOString()}>
        {formatHistoryTime(row.at, "hhmm-only")}
      </time>
      <span className="kb-guests__what kb-guests__what--wide">
        {actSentence(row, labelOf)}
        {row.reason !== undefined && (
          <>
            {" "}
            <GuestText text={row.reason} />
          </>
        )}
      </span>
      <span className="kb-guests__age">{relativeAge(row.at, now)}</span>
    </li>
  );
}

export function Activity({ grants, headSeq, now }: ActivityProps) {
  const [view, setView] = useState<View>("calls");
  const [grant, setGrant] = useState("");
  const [verb, setVerb] = useState("");
  const [refusedOnly, setRefusedOnly] = useState(false);
  const params: GuestFeedParams = useMemo(
    () => ({
      kind: view === "calls" ? "access" : "acts",
      grant: grant || undefined,
      verb: verb || undefined,
      // "Refused only" is the 4xx class: a paused, not-in-grant or throttled call. Decisions have no status.
      status: view === "calls" && refusedOnly ? "4" : undefined,
    }),
    [view, grant, verb, refusedOnly],
  );
  const feed = useGuestFeed(params, true);
  const labels = useMemo(() => new Map(grants.map((g) => [g.id, g.label] as const)), [grants]);
  const labelOf = (id: string): string => labels.get(id) ?? id;

  const first = feed.pages[0];
  const floor = first?.kind === "access" ? first.log_floor_at : null;
  const head = view === "calls" ? headSeq.access : headSeq.acts;
  const newer = first ? newerCount(head, first.head_seq) : 0;

  const callRows: GuestAccessRow[] = [];
  const actRows: GuestActRow[] = [];
  for (const p of feed.pages) {
    if (p.kind === "access") callRows.push(...p.rows);
    else actRows.push(...p.rows);
  }
  const runs = collapseCalls(callRows);
  const empty = view === "calls" ? runs.length === 0 : actRows.length === 0;
  const verbs: readonly string[] = view === "calls" ? CALL_VERBS : ACT_KINDS;

  const choose = (v: View) => {
    setView(v);
    setVerb("");
    setRefusedOnly(false);
  };

  return (
    <section className="kb-guests__activity" aria-labelledby="kb-guests-activity-h" data-testid="guests-activity">
      <h2 id="kb-guests-activity-h" className="kb-guests__h2">
        Activity
      </h2>
      <div className="kb-guests__segment" role="group" aria-label="Which activity" data-testid="guests-segment">
        <button type="button" className="kb-guests__btn" aria-pressed={view === "calls"} onClick={() => choose("calls")}>
          Calls
        </button>
        <button type="button" className="kb-guests__btn" aria-pressed={view === "decisions"} onClick={() => choose("decisions")}>
          Decisions
        </button>
      </div>
      <div className="kb-guests__filters" role="group" aria-label="Filters">
        <label className="kb-guests__field">
          <span>Key</span>
          <select className="kb-guests__select" value={grant} onChange={(e) => setGrant(e.target.value)} data-testid="guests-filter-grant">
            <option value="">every key</option>
            {grants.map((g) => (
              <option key={g.id} value={g.id}>
                {displayName(g.label)}
              </option>
            ))}
          </select>
        </label>
        <label className="kb-guests__field">
          <span>{view === "calls" ? "Call" : "Decision"}</span>
          <select className="kb-guests__select" value={verb} onChange={(e) => setVerb(e.target.value)} data-testid="guests-filter-verb">
            <option value="">any</option>
            {verbs.map((v) => (
              <option key={v} value={v}>
                {v}
              </option>
            ))}
          </select>
        </label>
        {view === "calls" && (
          <label className="kb-guests__field kb-guests__field--check">
            <input
              type="checkbox"
              checked={refusedOnly}
              onChange={(e) => setRefusedOnly(e.target.checked)}
              data-testid="guests-filter-refused"
            />
            <span>Refused only</span>
          </label>
        )}
      </div>

      {newer > 0 && (
        <button type="button" className="kb-guests__btn kb-guests__btn--newer" data-testid="guests-newer" onClick={feed.reload}>
          {newer} newer in the log
        </button>
      )}

      {feed.status === "loading" && <p className="kb-guests__quiet">Loading activity.</p>}
      {feed.status === "off" && <p className="kb-guests__quiet">The guest tier is off on this daemon.</p>}
      {feed.status === "denied" && <p className="kb-guests__quiet">This caller may not read the activity.</p>}
      {feed.status === "error" && (
        <p className="kb-guests__err" role="alert">
          Could not read the activity: {feed.error}
        </p>
      )}
      {feed.status === "ready" && empty && (
        <p className="kb-guests__quiet" data-testid="guests-activity-empty">
          {view === "calls" ? "No calls match." : "No decisions match."}
        </p>
      )}

      {feed.status === "ready" && view === "calls" && runs.length > 0 && (
        <div data-testid="guests-calls">
          {dayGroups(runs.map((r) => ({ ...r, at: r.row.at }))).map((g) => (
            <div key={g.day} className="kb-guests__day">
              <h3 className="kb-guests__day-h">{dayHeading(g.day)}</h3>
              <ol className="kb-guests__rows">
                {g.items.map((r) => (
                  <CallRowView key={r.row.seq} row={r.row} count={r.count} bytes={r.bytes_out} labelOf={labelOf} now={now} />
                ))}
              </ol>
            </div>
          ))}
        </div>
      )}
      {feed.status === "ready" && view === "decisions" && actRows.length > 0 && (
        <div data-testid="guests-decisions">
          {dayGroups(actRows).map((g) => (
            <div key={g.day} className="kb-guests__day">
              <h3 className="kb-guests__day-h">{dayHeading(g.day)}</h3>
              <ol className="kb-guests__rows">
                {g.items.map((r) => (
                  <ActRowView key={r.seq} row={r} labelOf={labelOf} now={now} />
                ))}
              </ol>
            </div>
          ))}
        </div>
      )}

      {feed.hasMore && (
        <button type="button" className="kb-guests__btn" disabled={feed.loadingMore} data-testid="guests-older" onClick={feed.loadMore}>
          Older
        </button>
      )}
      {view === "calls" && floor !== null && (
        <p className="kb-guests__quiet" data-testid="guests-floor">
          The log reaches back to {dateText(floor, now)}.
        </p>
      )}
    </section>
  );
}

export default Activity;
