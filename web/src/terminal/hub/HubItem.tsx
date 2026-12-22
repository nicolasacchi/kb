// TERMUI — one terminal on the Terminals page: the open link (name, run state
// with its time in state, what the terminal is doing, a line of facts) and the
// row actions beside it. Every string is a React text node; the state is the
// daemon's (see termHub / activity), never read off the screen. On a phone the
// row is the compact two-line card: name, then state and headline.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { relativeAge } from "../../lib/time";
import { Meter, toneForContext } from "../charts";
import { usePeekTrigger } from "../peek";
import { premintTicket } from "../ticketStash";
import { AttentionMarks } from "./AttentionMarks";
import { HubRowActions } from "./HubRowActions";
import { RunBadge } from "./RunBadge";
import { opensHere } from "./railModel";
import { RUN_LABEL } from "./runState";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "./termHub";

/** The prefs store announces its own changes (useTermPrefs): the row has nothing to tell the page. */
const prefsAnnounced = (): void => undefined;

export function HubItem({
  row,
  now,
  phone,
  onBusy,
}: {
  row: HubRow;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  phone: boolean;
  /** Phone: the row's rename input or sheet opened or closed. */
  onBusy: (id: string, busy: boolean) => void;
}): ReactElement {
  const { term, activity } = row;
  const { run } = row;
  const { headline } = activity;
  const peek = usePeekTrigger(term.id, { side: "below", disabled: phone });
  const age = term.started_unix > 0 ? relativeAge(term.started_unix, now) : "";
  const started = age === "" ? null : age === "now" ? "started just now" : `started ${age} ago`;
  const ctxLabel = activity.contextPct === null ? null : `Context ${Math.round(activity.contextPct)}%`;
  const live = run !== "ended";
  // A terminal that does not answer may have no harness to show: an unknown fact is left out, here
  // and in the chip below, never rendered as an empty piece.
  const name = [RUN_LABEL[run], row.title, term.harness, row.project, headline].filter((s) => s !== "").join(", ");
  return (
    <li
      className={`kb-hub__item${phone ? " kb-hub__item--phone" : ""}`}
      data-testid="hub-item"
      data-term={term.id}
      data-run={run}
      {...(phone ? { "data-tier": row.tier } : {})}
    >
      <Link
        className="kb-hub__row"
        to={buildHubUrl({ id: term.id })}
        state={FROM_HUB_STATE}
        data-testid="hub-row"
        data-tier={row.tier}
        data-run={run}
        data-term={term.id}
        aria-label={name}
        {...peek}
        onPointerDown={(e) => {
          // A touch press is as often the start of a scroll over the list as a tap: no ticket for it
          // (the terminal page mints its own when the tap does open it).
          if (e.pointerType !== "touch" && opensHere(e)) premintTicket(term.id);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") premintTicket(term.id);
        }}
      >
        <span className="kb-hub__nameline">
          {/* dir="auto": a name that starts right-to-left is cut at its END, never at its beginning. */}
          <span className="kb-hub__name" dir="auto">
            {row.title}
          </span>
          {row.pinned ? <Icon.Pin className="kb-hub__pinmark" width={12} height={12} aria-hidden="true" /> : null}
          {term.harness !== "" ? (
            <span className="kb-hub__harness" data-testid="hub-harness">
              {term.harness}
            </span>
          ) : null}
        </span>
        <span className="kb-hub__line2">
          <RunBadge run={run} since={activity.since} now={now} />
          <AttentionMarks termId={term.id} />
          <span className="kb-hub__headline" data-testid="hub-headline">
            {headline}
          </span>
        </span>
        {phone ? null : (
          <span className="kb-hub__facts" data-testid="hub-facts">
            {live && activity.model !== null ? (
              <span className="kb-hub__fact" data-fact="model">
                {activity.model}
              </span>
            ) : null}
            {live && activity.branch !== null ? (
              <span className="kb-hub__fact" data-fact="branch">
                <span className="kb-hub__fact-clip">{activity.branch}</span>
              </span>
            ) : null}
            {live && activity.costUsd !== null ? (
              <span className="kb-hub__fact" data-fact="cost">
                ${activity.costUsd.toFixed(2)}
              </span>
            ) : null}
            {live && ctxLabel !== null ? (
              <span className="kb-hub__fact kb-hub__fact--ctx" data-fact="context">
                <span>{ctxLabel}</span>
                <Meter
                  value={activity.contextPct}
                  label={ctxLabel}
                  tone={toneForContext(activity.contextPct)}
                  className="kb-hub__ctxmeter"
                />
              </span>
            ) : null}
            {started !== null ? (
              <span className="kb-hub__fact" data-fact="started">
                {started}
              </span>
            ) : null}
            {live && term.renderer === "fullscreen" ? (
              <span className="kb-hub__fact" data-fact="renderer">
                full screen
              </span>
            ) : null}
          </span>
        )}
      </Link>
      {/* HUBPHONE seam: the named slot the phone layout places; HUBACT fills it. */}
      <div className="kb-hub__actions" data-slot="hub-row-actions">
        <HubRowActions
          row={row}
          onPrefs={prefsAnnounced}
          {...(phone ? { onBusyChange: (b: boolean) => onBusy(term.id, b) } : {})}
        />
      </div>
    </li>
  );
}
