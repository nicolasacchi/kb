// HUBSWITCH — the collapsed switcher column: a 44 px rail with one state mark
// per terminal, in the list's order (the ones this tab holds, this project,
// everywhere, then the ended ones). A mark IS the switch: a link to its
// terminal, so nothing needs the list expanded first. The name is the hover
// preview's (the peek card), never a native tooltip.
// 44 px have no room for a second control beside a mark: a held terminal is
// disconnected from the open list or from its own title bar.
//
// An ended terminal is quieter by SIZE, not by ink: its mark is the 12 px
// drawing in the same 32 px button, after a divider, where a live one is
// 16 px. Its ink is the idle ink (a fainter one would fail a mark's 3:1), and
// its shape (a square with a dash) already tells it from an idle ring.

import { memo, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactElement } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { StateMark } from "@kb/ui/StateMark";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen } from "../focusIntent";
import { needWord } from "../needs/needsYou";
import { useTermAttention } from "../notify/attention";
import { usePeekTrigger } from "../peek";
import { useBesideId } from "../split/splitPage";
import { useTermStarts } from "../starts/useTermStarts";
import { opensHere, railMarkName } from "./railModel";
import type { RunState } from "./runState";
import { buildHubUrl, switchNavOptions, type HubRow } from "./termHub";
import { useFocusAfterSwitch } from "./useFocusAfterSwitch";
import { useRailScroll } from "./useRailScroll";
import { useSwitchGroups } from "./useSwitchGroups";

interface RailMarkProps {
  id: string;
  title: string;
  run: RunState;
  project: string;
  asks: boolean;
  finished: boolean;
  current: boolean;
  /** The other terminal of the page, beside the current one. */
  beside: boolean;
  tabbable: boolean;
  /**
   * Router state the link navigates with, stable per location: the from-hub marker one deeper for a switch;
   * the location's own state, unchanged, for the open terminal (a link to the current URL replaces the entry,
   * so a deeper marker there would count a history entry that was never pushed).
   */
  navState: unknown;
  onFocusMark: (id: string) => void;
}

const RailMark = memo(function RailMark({
  id,
  title,
  run,
  project,
  asks,
  finished,
  current,
  beside,
  tabbable,
  navState,
  onFocusMark,
}: RailMarkProps): ReactElement {
  const peek = usePeekTrigger(id, { disabled: current, side: "right" });
  return (
    <Link
      className="kb-hubrail__mark"
      to={buildHubUrl({ id })}
      state={navState}
      data-testid="hub-rail-mark"
      data-rail-mark=""
      data-term={id}
      data-run={run}
      aria-current={current ? "page" : undefined}
      data-beside={beside ? "" : undefined}
      aria-label={railMarkName({ title, run, project, asks, finished, onPage: beside })}
      tabIndex={tabbable ? 0 : -1}
      {...peek}
      onFocus={(e: FocusEvent<HTMLAnchorElement>) => {
        onFocusMark(id);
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
      <StateMark state={run} size={run === "ended" ? "sm" : "md"} />
      {asks || finished ? (
        <span
          className="kb-hubrail__dot"
          data-kind={asks ? "asks" : "finished"}
          data-testid="hub-rail-dot"
          aria-hidden="true"
        />
      ) : null}
    </Link>
  );
});

export function HubRail({ currentId }: { currentId: string | null }): ReactElement {
  const { rows, groups } = useSwitchGroups(currentId);
  const attention = useTermAttention();
  const besideId = useBesideId();
  // Read before its New session is pressed, so the launcher opens with its projects.
  useTermStarts();
  const location = useLocation();
  const navState = useMemo(() => switchNavOptions(location.state).state, [location.state]);
  const needs = useMemo(() => rows.reduce((n, r) => n + (r.run === "needs" ? 1 : 0), 0), [rows]);

  const [focusId, setFocusId] = useState<string | null>(null);
  // Roving tabindex: the focused mark while focus is in the rail, else the open terminal's, else the first.
  const stop = useMemo(
    () =>
      rovingStop(
        [...groups.open, ...groups.thisProject, ...groups.everywhere, ...groups.ended].map((r) => r.term.id),
        focusId,
        currentId,
      ),
    [groups, focusId, currentId],
  );

  // The scrollbar is hidden: an edge with more marks beyond it fades (hubSwitcher.css), and the open
  // terminal's mark is kept in sight until the reader scrolls the rail themselves.
  const marksRef = useRef<HTMLDivElement | null>(null);
  const { edges, release } = useRailScroll(marksRef, currentId, groups);
  useFocusAfterSwitch(marksRef, currentId, groups);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const t = e.target as HTMLElement;
    if (!t.hasAttribute("data-rail-mark")) return;
    const marks = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-rail-mark]")];
    const next = rovingIndex(e.key, marks.indexOf(t), marks.length);
    if (next === null) return;
    e.preventDefault();
    release(); // the focus move scrolls the rail: that is the reader's scroll
    marks[next].focus();
  };
  // Focus left the rail: the open terminal's mark is the tab stop again.
  const onBlur = (e: FocusEvent<HTMLElement>): void => {
    if (!e.currentTarget.contains(e.relatedTarget)) setFocusId(null);
  };

  const mark = (r: HubRow): ReactElement => {
    const id = r.term.id;
    const att = attention[id];
    return (
      <RailMark
        key={id}
        id={id}
        title={r.title}
        run={r.run}
        project={r.project}
        asks={att?.asks === true}
        finished={att?.finishedUnseen === true}
        current={id === currentId}
        beside={id === besideId && id !== currentId}
        tabbable={id === stop}
        navState={id === currentId ? (location.state as unknown) : navState}
        onFocusMark={setFocusId}
      />
    );
  };
  const live = groups.thisProject.length + groups.everywhere.length;
  const separator = <span className="kb-hubrail__sep" role="separator" data-testid="hub-rail-sep" />;

  return (
    <div className="kb-hubrail" data-testid="hub-rail" role="group" aria-label="Terminals">
      {needs > 0 ? (
        <span className="kb-hubrail__needs" data-testid="hub-rail-needs" title={`${needs} ${needWord(needs)}`}>
          {needs}
          <span className="kb-hubrail__sr"> {needWord(needs)}</span>
        </span>
      ) : null}
      <div
        className="kb-hubrail__marks"
        data-testid="hub-rail-marks"
        data-fade-top={edges.top ? "" : undefined}
        data-fade-bottom={edges.bottom ? "" : undefined}
        ref={marksRef}
        onKeyDown={onKeyDown}
        onBlur={onBlur}
        onWheel={release}
        onTouchMove={release}
      >
        {groups.open.length > 0 ? (
          <div className="kb-hubrail__open" role="group" aria-label="Open" data-testid="hub-rail-open">
            {groups.open.map(mark)}
          </div>
        ) : null}
        {groups.open.length > 0 && live + groups.ended.length > 0 ? separator : null}
        {groups.thisProject.map(mark)}
        {groups.thisProject.length > 0 && groups.everywhere.length > 0 ? separator : null}
        {groups.everywhere.map(mark)}
        {live > 0 && groups.ended.length > 0 ? separator : null}
        {groups.ended.map(mark)}
      </div>
      <div className="kb-hubrail__foot">
        <Link
          className="kb-hubrail__link"
          to={buildHubUrl({ launch: true, from: currentId })}
          data-testid="hub-rail-new"
          aria-label="New session"
          title="New session"
        >
          <Icon.Plus aria-hidden="true" />
        </Link>
        <Link
          className="kb-hubrail__link"
          to="/terminals"
          data-testid="hub-rail-all"
          aria-label="All terminals"
          title="All terminals"
        >
          <Icon.TerminalHub aria-hidden="true" />
        </Link>
      </div>
    </div>
  );
}
