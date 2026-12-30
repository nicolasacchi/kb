// HUBSWITCH — the hub's switcher column on /terminals/:id (desktop), open. The
// same client join the hub list runs (joinHub -> orderHub), grouped "This
// project" (or "This group") / "Everywhere" with a collapsed Completed group, needs-you first.
// Above them, once this tab holds two terminals or more, "Open": the held ones
// in the order they were opened, each with a control that disconnects it.
// Every row of a terminal that is not on the page also has a control that opens
// it beside the active one (`split/`); the other terminal of the page is tagged.
// Each row says what its terminal is doing: the automatic name, the run state
// in a word with its elapsed time, TERMNOTIFY's attention marks, the activity
// headline and the context meter. Fetches nothing of its own (useSwitchRows
// reads the two shared hooks). The `terminals` key scope is mounted by
// HubFrame, so the keys work whether the column is open or collapsed.

import { memo, useCallback, useLayoutEffect, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent, type MouseEvent, type ReactElement } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { StateMark } from "@kb/ui/StateMark";
import { useNowTick } from "../../hooks/useNowTick";
import { originWords, rowCount } from "../../lib/sessionWays";
import { Meter, RunTally, toneForContext } from "../charts";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen } from "../focusIntent";
import { needWord } from "../needs/needsYou";
import { usePeekTrigger } from "../peek";
import { openBeside, useBesideId } from "../split/splitPage";
import { AttentionMarks } from "./AttentionMarks";
import { titleAmongOthers } from "./autoName";
import { RunBadge } from "./RunBadge";
import { opensHere, runSummary } from "./railModel";
import { countRuns, type RunState } from "./runState";
import { disconnectNames } from "./switchModel";
import { buildHubUrl, switchNavOptions, type HubRow, type HubTier } from "./termHub";
import { useDisconnect } from "./useDisconnect";
import { useFocusAfterSwitch } from "./useFocusAfterSwitch";
import { useSwitchGroups } from "./useSwitchGroups";
import "../../styles/hubSwitcher.css";

/** Primitives only (plus three stable references), so a memoised row re-renders when ITS terminal changes. */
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
  /** The session it came from, in words; "" when it came from none. */
  cameFrom: string;
  /** "2 ways", on the first of them; "" otherwise. */
  ways: string;
  /** Unix seconds the run state began, when known. */
  since: number | null;
  contextPct: number | null;
  current: boolean;
  /** The other terminal of the page, beside the current one. */
  beside: boolean;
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
  /** A row of the Open group: let go of its terminal. Null in every other group. */
  onDisconnect: ((id: string) => void) | null;
  /** Open it beside the active terminal. Null where no terminal is open. */
  onBeside: ((e: MouseEvent, id: string) => void) | null;
  /** What that control is called: no two rows of the group share it. */
  disconnectName?: string;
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
  cameFrom,
  ways,
  since,
  contextPct,
  current,
  beside,
  tabbable,
  now,
  navState,
  onFocusRow,
  onDisconnect,
  onBeside,
  disconnectName,
}: SwitchRowProps): ReactElement {
  const peek = usePeekTrigger(id, { disabled: current, side: "right" });
  const pct = contextPct === null ? null : Math.round(contextPct);
  // An unknown fact (a terminal that does not answer may have no harness) is left out, separator and all.
  const meta = [project, harness, fullScreen ? "own screen" : "", ways].filter((s) => s !== "").join(" \u00b7 ");
  const name = (
    <span className="kb-hubsw__name" dir="auto">
      {title}
    </span>
  );
  const canBeside = onBeside !== null && !current && !beside;
  // One class per control: the name line and, under a finger, the row keep clear of them.
  const cls = `kb-hubsw__item${onDisconnect === null ? "" : " kb-hubsw__item--open"}${canBeside ? " kb-hubsw__item--beside" : ""}`;
  // No aria-label: the link is named by its content, which reads title, run word, project and harness in order.
  return (
    <li className={cls}>
      <Link
        className="kb-hubsw__row"
        to={buildHubUrl({ id })}
        state={navState}
        data-testid="switch-row"
        data-switch-row=""
        data-term={id}
        data-tier={tier}
        data-run={run}
        data-beside={beside ? "" : undefined}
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
                if (opensHere(e)) prepareTerminal(id);
              }
        }
        onKeyDown={
          current
            ? undefined
            : (e) => {
                if (e.key === "Enter") prepareTerminal(id);
              }
        }
        onClick={(e) => focusOnOpen(e, id)}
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
          {beside ? (
            <span className="kb-hubsw__onpage" data-testid="switch-on-page">
              on this page
            </span>
          ) : null}
          {meta !== "" ? <span className="kb-hubsw__meta">{meta}</span> : null}
        </span>
        <span className="kb-hubsw__line" data-testid="switch-headline" dir="auto">
          {headline}
        </span>
        {cameFrom === "" ? null : (
          <span className="kb-hubsw__meta" data-testid="ways-line" dir="auto">
            {cameFrom}
          </span>
        )}
        {pct !== null ? (
          <span className="kb-hubsw__ctx" data-testid="switch-context">
            <Meter value={contextPct} label={`Context ${pct}%`} tone={toneForContext(contextPct)} />
            <span className="kb-hubsw__ctx-text" aria-hidden="true">
              Context {pct}%
            </span>
          </span>
        ) : null}
      </Link>
      {/* Beside the link, never in it, and always drawn. It is the tab stop after its own row, so Tab from a
          focused row reaches it and the list stays one stop for every other row. */}
      {onDisconnect !== null ? (
        <button
          type="button"
          className="kb-hubsw__close"
          data-testid="switch-disconnect"
          aria-label={disconnectName}
          title="Disconnect. The terminal keeps running."
          tabIndex={tabbable ? 0 : -1}
          onFocus={() => onFocusRow(id)}
          onClick={() => onDisconnect(id)}
        >
          <Icon.X aria-hidden="true" />
        </button>
      ) : null}
      {canBeside ? (
        <button
          type="button"
          className="kb-hubsw__close kb-hubsw__close--beside"
          data-testid="switch-beside"
          aria-label={`Open ${titleAmongOthers({ title, project, harness })} beside`}
          title="Open beside"
          tabIndex={tabbable ? 0 : -1}
          onFocus={() => onFocusRow(id)}
          onClick={(e) => onBeside(e, id)}
        >
          <Icon.SplitView aria-hidden="true" />
        </button>
      ) : null}
    </li>
  );
});

export function HubSwitcher({
  currentId,
  atEnded = false,
  onEndedShown,
}: {
  currentId: string | null;
  /** Mount with the Ended group unfolded and the focus on its first row; `onEndedShown` says it is done. */
  atEnded?: boolean;
  onEndedShown?: () => void;
}): ReactElement {
  const now = useNowTick();
  const { rows: all, groups, here } = useSwitchGroups(currentId);
  const location = useLocation();
  const navState = useMemo(() => switchNavOptions(location.state).state, [location.state]);
  // Everything the header and the headings count, once per data change (never per clock tick).
  const stats = useMemo(() => {
    const open = groups.open.map((r) => r.run);
    const mine = groups.thisProject.map((r) => r.run);
    const elsewhere = groups.everywhere.map((r) => r.run);
    // An ended terminal stays in Open while it is held; it is still not a live one.
    const live = [...open, ...mine, ...elsewhere].filter((r) => r !== "ended");
    return {
      live: countRuns(live),
      liveCount: live.length,
      open: runSummary(open),
      thisProject: runSummary(mine),
      everywhere: runSummary(elsewhere),
    };
  }, [groups]);

  const closeNames = useMemo(() => disconnectNames(groups.open), [groups.open]);
  const listRef = useRef<HTMLElement | null>(null);
  // In this order: a disconnect has its own place for the focus, and the regrouping hook acts only on a focus
  // that would otherwise be lost.
  const disconnect = useDisconnect(listRef, currentId, groups.open);
  const besideId = useBesideId();
  const navigate = useNavigate();
  const { state } = location;
  const openNext = useCallback(
    (e: MouseEvent, id: string): void => {
      if (currentId === null) return;
      focusOnOpen(e, id);
      prepareTerminal(id);
      openBeside(navigate, currentId, id, switchNavOptions(state));
    },
    [navigate, currentId, state],
  );
  useFocusAfterSwitch(listRef, currentId, groups);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [endedOpen, setEndedOpen] = useState(atEnded);
  useLayoutEffect(() => {
    if (!atEnded) return;
    const group = listRef.current?.querySelector<HTMLElement>(".kb-hubsw__ended");
    const panel = listRef.current?.closest<HTMLElement>(".kb-hubframe__panel");
    // The group at the top of the list's own scroller, so its rows are in sight and not only its first one.
    if (group && panel) panel.scrollTop += group.getBoundingClientRect().top - panel.getBoundingClientRect().top;
    group?.querySelector<HTMLElement>("[data-switch-row]")?.focus();
    onEndedShown?.();
  }, [atEnded, onEndedShown]);
  // Roving tabindex over the rows that can take focus: the focused row while focus is in the list, else the
  // open terminal's, else the first. A row folded away under Completed is never the stop; with no other
  // row the list is entered through the Completed summary, which is a tab stop of its own.
  const stop = useMemo(() => {
    const visible = [...groups.open, ...groups.thisProject, ...groups.everywhere, ...(endedOpen ? groups.ended : [])];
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

  const rowIn = (r: HubRow, onDisconnect: ((id: string) => void) | null): ReactElement => (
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
      cameFrom={r.term.origin === undefined ? "" : originWords(r.term.origin)}
      ways={rowCount(r.term) ?? ""}
      since={r.activity.since}
      contextPct={r.activity.contextPct}
      current={r.term.id === currentId}
      beside={r.term.id === besideId && r.term.id !== currentId}
      tabbable={r.term.id === stop}
      now={now}
      navState={r.term.id === currentId ? (location.state as unknown) : navState}
      onFocusRow={setFocusId}
      onDisconnect={onDisconnect}
      onBeside={currentId === null ? null : openNext}
      disconnectName={closeNames.get(r.term.id)}
    />
  );
  const row = (r: HubRow): ReactElement => rowIn(r, null);
  const openRow = (r: HubRow): ReactElement => rowIn(r, disconnect);

  const group = (
    title: string,
    rows: HubRow[],
    summary: string,
    testId: string,
    item: (r: HubRow) => ReactElement = row,
  ): ReactElement | null =>
    rows.length === 0 ? null : (
      <section className="kb-hubsw__group" data-testid={testId} aria-label={title}>
        <div className="kb-hubsw__grouphead">
          <h3 className="kb-hubsw__heading">{title}</h3>
          <span className="kb-hubsw__summary" data-testid="switch-group-summary">
            {summary}
          </span>
        </div>
        <ul className="kb-hubsw__list">{rows.map(item)}</ul>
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
          {group("Open", groups.open, stats.open, "switch-open", openRow)}
          {group(here, groups.thisProject, stats.thisProject, "switch-this")}
          {group("Everywhere", groups.everywhere, stats.everywhere, "switch-everywhere")}
          {groups.ended.length > 0 && (
            <details
              className="kb-hubsw__ended"
              data-testid="switch-ended"
              open={endedOpen}
              onToggle={(e) => setEndedOpen(e.currentTarget.open)}
            >
              <summary>Ended ({groups.ended.length})</summary>
              <ul className="kb-hubsw__list">{groups.ended.map(row)}</ul>
            </details>
          )}
        </>
      )}
    </nav>
  );
}
