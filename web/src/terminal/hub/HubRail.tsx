// HUBSWITCH — the collapsed switcher column: a 44 px rail with one tile per
// terminal, in the list's order (the ones this tab holds, this project or
// named group, everywhere). A tile IS the switch: a link to its terminal, so nothing needs
// the list expanded first. It says WHICH terminal it is by two letters of the
// title over a quiet colour of the project (`railTiles.ts`), and what it does by
// the state mark in its corner. The whole name is the hover preview's (the peek
// card), never a native tooltip.
// 44 px have no room for a second control beside a tile: a held terminal is
// disconnected from the open list or from its own title bar.
//
// Ended terminals are one button with their count, which opens the list at
// them. Only one the operator is looking at or holds keeps its tile.

import { memo, useMemo, useRef, useState, type CSSProperties, type FocusEvent, type KeyboardEvent, type ReactElement } from "react";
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
import { railLetters } from "./railLetters";
import { projectHue, splitEnded } from "./railTiles";
import type { RunState } from "./runState";
import { buildHubUrl, switchNavOptions, type HubRow } from "./termHub";
import { useFocusAfterSwitch } from "./useFocusAfterSwitch";
import { useHeldIds } from "./useHeldIds";
import { useRailScroll } from "./useRailScroll";
import { useSwitchGroups } from "./useSwitchGroups";

interface RailMarkProps {
  id: string;
  title: string;
  /** Two letters that no other tile of the rail has. */
  letters: string;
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
  letters,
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
      style={{ "--hubrail-hue": projectHue(project) } as CSSProperties}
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
      <span className="kb-hubrail__letters" data-testid="hub-rail-letters" aria-hidden="true">
        {letters}
      </span>
      <span className="kb-hubrail__state">
        <StateMark state={run} />
      </span>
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

/** `onShowEnded` opens the list at its ended terminals. */
export function HubRail({ currentId, onShowEnded }: { currentId: string | null; onShowEnded: () => void }): ReactElement {
  const { rows, groups } = useSwitchGroups(currentId);
  const attention = useTermAttention();
  const besideId = useBesideId();
  const held = useHeldIds();
  // What the rail draws, in its order; a new value whenever that changes.
  const tiles = useMemo(() => {
    const { kept, folded } = splitEnded(groups.ended, { currentId, besideId, held });
    return { kept, folded, all: [...groups.open, ...groups.thisProject, ...groups.everywhere, ...kept] };
  }, [groups, currentId, besideId, held]);
  // Each terminal keeps its letters while its name is the same.
  const letters = useMemo(() => railLetters(tiles.all), [tiles]);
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
        tiles.all.map((r) => r.term.id),
        focusId,
        currentId,
      ),
    [tiles, focusId, currentId],
  );

  // The scrollbar is hidden: an edge with more marks beyond it fades (hubSwitcher.css), and the open
  // terminal's mark is kept in sight until the reader scrolls the rail themselves.
  const marksRef = useRef<HTMLDivElement | null>(null);
  const { edges, release } = useRailScroll(marksRef, currentId, tiles);
  useFocusAfterSwitch(marksRef, currentId, tiles);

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
        letters={letters.get(id)?.letters ?? ""}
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
        {tiles.kept.map(mark)}
        {/* A tab stop of its own, as the Ended line of the list is. */}
        {tiles.folded > 0 ? (
          <button
            type="button"
            className="kb-hubrail__ended"
            data-testid="hub-rail-ended"
            data-rail-ended=""
            aria-label={`${tiles.folded} ended: show them`}
            title={`${tiles.folded} ended: show them`}
            onClick={onShowEnded}
          >
            <StateMark state="ended" decorative />
            <span aria-hidden="true">{tiles.folded}</span>
          </button>
        ) : null}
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
