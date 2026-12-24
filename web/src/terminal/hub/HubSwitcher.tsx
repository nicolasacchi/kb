// HUBSWITCH — the hub's switcher column on /terminals/:id (desktop), open. The
// same client join the hub list runs (joinHub -> orderHub), grouped "This
// project" / "Everywhere" with a collapsed Completed group, needs-you first.
// Each row says what its terminal is doing: the automatic name, the run state
// in a word with its elapsed time, TERMNOTIFY's attention marks, the activity
// headline and the context meter. Fetches nothing of its own (useSwitchRows
// reads the two shared hooks). The `terminals` key scope is mounted by
// HubFrame, so the keys work whether the column is open or collapsed.

import { memo, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactElement } from "react";
import { Link, useLocation } from "react-router-dom";
import { StateMark } from "@kb/ui/StateMark";
import { useNowTick } from "../../hooks/useNowTick";
import { Meter, RunTally, toneForContext } from "../charts";
import { needWord } from "../needs/needsYou";
import { usePeekTrigger } from "../peek";
import { premintTicket } from "../ticketStash";
import { AttentionMarks } from "./AttentionMarks";
import { RunBadge } from "./RunBadge";
import { opensHere, rovingIndex, rovingStop, runSummary } from "./railModel";
import { countRuns, type RunState } from "./runState";
import { buildHubUrl, switchNavOptions, type HubRow, type HubTier } from "./termHub";
import { useFocusAfterSwitch } from "./useFocusAfterSwitch";
import { useSwitchGroups } from "./useSwitchGroups";
import "../../styles/hubSwitcher.css";

/** Primitives only (plus two stable references), so a memoised row re-renders when ITS terminal changes. */
interface SwitchRowProps {
  id: string;
  title: string;
  run: RunState;
  tier: HubTier;
  pinned: boolean;
  project: string;
  harness: string;
  fullScreen: boolean;
  headline: string;
  /** Unix seconds the run state began, when known. */
  since: number | null;
  contextPct: number | null;
  current: boolean;
  tabbable: boolean;
  /** The clock tick, for the badge's elapsed time only. */
  now: number;
  /**
   * Router state the link navigates with, stable per location: the from-hub marker one deeper for a switch;
   * the location's own state, unchanged, for the open terminal (a link to the current URL replaces the entry,
   * so a deeper marker there would count a history entry that was never pushed).
   */
  navState: unknown;
  onFocusRow: (id: string) => void;
}

const SwitchRow = memo(function SwitchRow({
  id,
  title,
  run,
  tier,
  pinned,
  project,
  harness,
  fullScreen,
  headline,
  since,
  contextPct,
  current,
  tabbable,
  now,
  navState,
  onFocusRow,
}: SwitchRowProps): ReactElement {
  const peek = usePeekTrigger(id, { disabled: current, side: "right" });
  const pct = contextPct === null ? null : Math.round(contextPct);
  // An unknown fact (a terminal that does not answer may have no harness) is left out, separator and all.
  const meta = [project, harness, fullScreen ? "full screen" : ""].filter((s) => s !== "").join(" \u00b7 ");
  const name = (
    <span className="kb-hubsw__name" dir="auto">
      {title}
    </span>
  );
  // No aria-label: the link is named by its content, which reads title, run word, project and harness in order.
  return (
    <li className="kb-hubsw__item">
      <Link
        className="kb-hubsw__row"
        to={buildHubUrl({ id })}
        state={navState}
        data-testid="switch-row"
        data-switch-row=""
        data-term={id}
        data-tier={tier}
        data-run={run}
        aria-current={current ? "page" : undefined}
        tabIndex={tabbable ? 0 : -1}
        {...peek}
        onFocus={(e: FocusEvent<HTMLAnchorElement>) => {
          onFocusRow(id);
          peek.onFocus(e);
        }}
        onPointerDown={
          current
            ? undefined
            : (e) => {
                if (opensHere(e)) premintTicket(id);
              }
        }
        onKeyDown={
          current
            ? undefined
            : (e) => {
                if (e.key === "Enter") premintTicket(id);
              }
        }
      >
        {pinned ? (
          <span className="kb-hubsw__top">
            {name}
            <span className="kb-hubsw__pin" data-testid="switch-pin">
              <StateMark state="pinned" />
            </span>
          </span>
        ) : (
          name
        )}
        <span className="kb-hubsw__sub">
          <RunBadge run={run} since={since} now={now} />
          <AttentionMarks termId={id} />
          {meta !== "" ? <span className="kb-hubsw__meta">{meta}</span> : null}
        </span>
        <span className="kb-hubsw__line" data-testid="switch-headline" dir="auto">
          {headline}
        </span>
        {pct !== null ? (
          <span className="kb-hubsw__ctx" data-testid="switch-context">
            <Meter value={contextPct} label={`Context ${pct}%`} tone={toneForContext(contextPct)} />
            <span className="kb-hubsw__ctx-text" aria-hidden="true">
              Context {pct}%
            </span>
          </span>
        ) : null}
      </Link>
    </li>
  );
});

export function HubSwitcher({ currentId }: { currentId: string | null }): ReactElement {
  const now = useNowTick();
  const { rows: all, groups } = useSwitchGroups(currentId);
  const location = useLocation();
  const navState = useMemo(() => switchNavOptions(location.state).state, [location.state]);
  // Everything the header and the headings count, once per data change (never per clock tick).
  const stats = useMemo(() => {
    const here = groups.thisProject.map((r) => r.run);
    const elsewhere = groups.everywhere.map((r) => r.run);
    return {
      live: countRuns([...here, ...elsewhere]),
      liveCount: here.length + elsewhere.length,
      thisProject: runSummary(here),
      everywhere: runSummary(elsewhere),
    };
  }, [groups]);

  const listRef = useRef<HTMLElement | null>(null);
  useFocusAfterSwitch(listRef, currentId);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [endedOpen, setEndedOpen] = useState(false);
  // Roving tabindex over the rows that can take focus: the focused row while focus is in the list, else the
  // open terminal's, else the first. A row folded away under Completed is never the stop; with no other
  // row the list is entered through the Completed summary, which is a tab stop of its own.
  const stop = useMemo(() => {
    const visible = [...groups.thisProject, ...groups.everywhere, ...(endedOpen ? groups.ended : [])];
    return rovingStop(
      visible.map((r) => r.term.id),
      focusId,
      currentId,
    );
  }, [groups, endedOpen, focusId, currentId]);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const t = e.target as HTMLElement;
    if (!t.hasAttribute("data-switch-row")) return;
    const links = [...(listRef.current?.querySelectorAll<HTMLElement>("[data-switch-row]") ?? [])].filter(
      (el) => el.closest("details:not([open])") === null,
    );
    const next = rovingIndex(e.key, links.indexOf(t), links.length);
    if (next === null) return;
    e.preventDefault();
    links[next].focus();
  };
  // Focus left the list: the open terminal's row is the tab stop again.
  const onBlur = (e: FocusEvent<HTMLElement>): void => {
    if (!e.currentTarget.contains(e.relatedTarget)) setFocusId(null);
  };

  const row = (r: HubRow): ReactElement => (
    <SwitchRow
      key={r.term.id}
      id={r.term.id}
      title={r.title}
      run={r.run}
      tier={r.tier}
      pinned={r.pinned}
      project={r.project}
      harness={r.term.harness}
      fullScreen={r.term.renderer === "fullscreen"}
      headline={r.activity.headline}
      since={r.activity.since}
      contextPct={r.activity.contextPct}
      current={r.term.id === currentId}
      tabbable={r.term.id === stop}
      now={now}
      navState={r.term.id === currentId ? (location.state as unknown) : navState}
      onFocusRow={setFocusId}
    />
  );

  const group = (title: string, rows: HubRow[], summary: string, testId: string): ReactElement | null =>
    rows.length === 0 ? null : (
      <section className="kb-hubsw__group" data-testid={testId} aria-label={title}>
        <div className="kb-hubsw__grouphead">
          <h3 className="kb-hubsw__heading">{title}</h3>
          <span className="kb-hubsw__summary" data-testid="switch-group-summary">
            {summary}
          </span>
        </div>
        <ul className="kb-hubsw__list">{rows.map(row)}</ul>
      </section>
    );

  return (
    <nav
      className="kb-hubsw"
      aria-label="Switch terminal"
      data-testid="hub-switcher"
      ref={listRef}
      onKeyDown={onKeyDown}
      onBlur={onBlur}
    >
      <header className="kb-hubsw__head">
        <span className="kb-hubsw__title">Terminals</span>
        <span
          className={`kb-hubsw__count${stats.live.needs > 0 ? " is-needs" : ""}`}
          data-testid="switch-needs-count"
        >
          {stats.live.needs} {needWord(stats.live.needs)}
        </span>
        {stats.liveCount > 0 ? (
          <div className="kb-hubsw__tally" data-testid="switch-tally">
            <RunTally counts={stats.live} label="Live terminals by state" />
          </div>
        ) : null}
      </header>
      {all.length === 0 ? (
        <p className="kb-hubsw__empty" data-testid="switch-empty">
          No terminals yet.
        </p>
      ) : (
        <>
          {group("This project", groups.thisProject, stats.thisProject, "switch-this")}
          {group("Everywhere", groups.everywhere, stats.everywhere, "switch-everywhere")}
          {groups.ended.length > 0 && (
            <details
              className="kb-hubsw__ended"
              data-testid="switch-ended"
              open={endedOpen}
              onToggle={(e) => setEndedOpen(e.currentTarget.open)}
            >
              <summary>Completed ({groups.ended.length})</summary>
              <ul className="kb-hubsw__list">{groups.ended.map(row)}</ul>
            </details>
          )}
        </>
      )}
    </nav>
  );
}
