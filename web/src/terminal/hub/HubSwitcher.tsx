// HUBSWITCH — the column of terminals on /terminals/:id (desktop), at every
// width: the live terminals in the blocks and the order of `columnOrder.ts` (named
// groups, then projects), and the ended ones under a button. Nothing here moves
// a row but the operator (`order/`): opening a terminal, a question or a state
// changes what a row says, never where it stands, and so does a change of the
// width. What a row shows is `ColumnRow.tsx`.
//
// Small and medium, the blocks have no headings: the picture and its colour say
// the project, and a line ends a named group. The large column has the heading
// of each block with its count of states, which can be dragged or moved with the
// keys (`order/useBlockOrder.ts`), the way back from an order of the operator's, the picture of the project to change, and on each row what can be
// done with it.
//
// An ended terminal that is open, beside the open one or held by this tab stays
// in sight; the others are folded in the button, which in a smaller column makes
// it large first.
//
// Fetches nothing of its own (useSwitchRows reads the two shared hooks). The
// `terminals` key scope is mounted by HubFrame.
//
// At its head one button says what this window is about, everything or one project or named group, and changes it
// (`ScopeChoice.tsx`). The column lists that one's terminals alone (`scope.ts`): a terminal from elsewhere that is open
// here has no row, and the lines at the foot say so (`ColumnFoot.tsx`).

import { Fragment, useCallback, useLayoutEffect, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { originWords, rowCount } from "../../lib/sessionWays";
import { RunTally } from "../charts";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen } from "../focusIntent";
import { needWord } from "../needs/needsYou";
import { useTermAttention } from "../notify/attention";
import { ByNameMenu, OrderMenu } from "../order/OrderMenu";
import { keepsOrder } from "../order/ownOrder";
import { bothOrders, useBlockOrder } from "../order/useBlockOrder";
import { ORDER_KEYS, useRowOrder } from "../order/useRowOrder";
import { openBeside, useBesideId } from "../split/splitPage";
import { NUMBERED } from "../switcher/jumpRows";
import { useTermStarts } from "../starts/useTermStarts";
import { ColumnClock } from "./columnClock";
import { columnBlocks, type ColumnBlock } from "./columnOrder";
import { ColumnFoot } from "./ColumnFoot";
import { ColumnRow } from "./ColumnRow";
import { ICON_NAMES, useProjectIcons } from "./projectIcons";
import { ProjectIconMenu } from "./ProjectIcon";
import { runSummary } from "./railModel";
import { countRuns } from "./runState";
import { ScopeChoice } from "./ScopeChoice";
import { scopeKey, useScope } from "./scopeHere";
import { shortWords } from "./shortWords";
import { disconnectNames } from "./switchModel";
import { buildHubUrl, switchNavOptions, type HubRow } from "./termHub";
import { useDisconnect } from "./useDisconnect";
import { useFocusAfterSwitch } from "./useFocusAfterSwitch";
import { useHeldIds } from "./useHeldIds";
import { useRailScroll } from "./useRailScroll";
import { useSwitchColumn } from "./useSwitchColumn";
import "../../styles/hubSwitcher.css";

export function HubSwitcher({
  currentId,
  full = true,
  handle = null,
  onGrow,
}: {
  currentId: string | null;
  /** The column shows everything (its large size). */
  full?: boolean;
  /** The control of the column's size, at its head. */
  handle?: ReactNode;
  /** Make the column large. */
  onGrow?: () => void;
}): ReactElement {
  const { rows: all, inside, column } = useSwitchColumn();
  const scope = useScope();
  const { blocks, ended, open } = column;
  const attention = useTermAttention();
  const besideId = useBesideId();
  const held = useHeldIds();
  // Read before its New session is pressed, so the launcher opens with its projects.
  useTermStarts();
  const location = useLocation();
  // Everything the header and the headings count, once per data change (never per clock tick).
  const stats = useMemo(() => {
    const live = blocks.flatMap((b) => b.rows.map((r) => r.run));
    return {
      live: countRuns(live),
      liveCount: live.length,
      blocks: new Map(blocks.map((b) => [b.key, runSummary(b.rows.map((r) => r.run))])),
    };
  }, [blocks]);

  // The ended rows on show. Folded away again when the column gets smaller: there they have no list to be in.
  const [endedOpen, setEndedOpen] = useState(false);
  if (!full && endedOpen) setEndedOpen(false);
  const drawn = useMemo(() => {
    const live = blocks.flatMap((b) => b.rows);
    const kept = new Set(ended.map((r) => r.term.id).filter((id) => id === currentId || id === besideId || held.includes(id)));
    const inSight = (r: HubRow): boolean => endedOpen || kept.has(r.term.id);
    return { live, inSight, folded: ended.length - kept.size, visible: [...live, ...ended.filter(inSight)] };
  }, [blocks, ended, currentId, besideId, held, endedOpen]);
  const words = useMemo(() => shortWords([...drawn.live, ...ended]), [drawn.live, ended]);
  // The numbers of the list that Alt+J opens.
  const numbers = useMemo(() => new Map(drawn.live.slice(0, NUMBERED).map((r, i) => [r.term.id, i + 1])), [drawn.live]);
  // A string, so that the array keeps its identity while the projects are the same.
  const projectKey = JSON.stringify([...new Set([...drawn.live, ...ended].map((r) => r.project))]);
  const icons = useProjectIcons(useMemo(() => JSON.parse(projectKey) as string[], [projectKey]));

  const closeNames = useMemo(() => disconnectNames(open), [open]);
  const scrollRef = useRef<HTMLDivElement | null>(null);
  // In this order: a disconnect has its own place for the focus, and the other hook acts only on a focus
  // that would otherwise be lost.
  const isInside = (id: string): boolean => inside.some((r) => r.term.id === id);
  const disconnect = useDisconnect(scrollRef, currentId, column, isInside);
  const navigate = useNavigate();
  // Read at the press, so that the rows keep one handler: a switch changes all three.
  const at = useRef({ navigate, currentId, state: location.state as unknown });
  at.current = { navigate, currentId, state: location.state as unknown };
  const openNext = useCallback((e: MouseEvent, id: string): void => {
    const { navigate: go, currentId: anchor, state } = at.current;
    if (anchor === null) return;
    focusOnOpen(e, id);
    prepareTerminal(id);
    openBeside(go, anchor, id, switchNavOptions(state));
  }, []);
  // The scrollbar is hidden: an edge with more rows beyond it fades (hubSwitcher.css), and the open
  // terminal's row is kept in sight until the reader scrolls the column themselves.
  const { edges, release } = useRailScroll(scrollRef, currentId, drawn);
  useFocusAfterSwitch(scrollRef, currentId, drawn);

  const [focusId, setFocusId] = useState<string | null>(null);
  // Roving tabindex over the rows in sight: the focused row while focus is in the list, else the
  // open terminal's, else the first. With no row in sight the list is entered through the button of
  // the ended ones, which is a tab stop of its own.
  const stop = useMemo(
    () =>
      rovingStop(
        drawn.visible.map((r) => r.term.id),
        focusId,
        currentId,
      ),
    [drawn, focusId, currentId],
  );

  // The ended button of a smaller column: once it is large they are shown, from their first one on.
  const [wantEnded, setWantEnded] = useState(false);
  if (wantEnded && full && !endedOpen) setEndedOpen(true);
  useLayoutEffect(() => {
    if (!wantEnded) return;
    // Not large after all (a window too narrow for it): the wish does not wait for another time.
    if (full && !endedOpen) return;
    setWantEnded(false);
    if (!full) return;
    release();
    const box = scrollRef.current;
    const group = box?.querySelector<HTMLElement>(".kb-hubsw__ended");
    // The group at the top of the column, so its rows are in sight and not only its first one.
    if (box && group) box.scrollTop += group.getBoundingClientRect().top - box.getBoundingClientRect().top;
    group?.querySelector<HTMLElement>("[data-switch-row]")?.focus();
  }, [wantEnded, full, endedOpen, release]);
  const toggleEnded = (): void => {
    if (full) {
      setEndedOpen(!endedOpen);
      return;
    }
    setWantEnded(true);
    onGrow?.();
  };

  const lists = useMemo(() => blocks.map((b) => b.rows), [blocks]);
  const { onKey: moveKey, handlers: moving } = useRowOrder(scrollRef, all, lists, ".kb-hubsw__item");
  const { order: blockOrder, onKey: blockMoveKey, handlers: blocksMoving } = useBlockOrder(scrollRef, all, blocks, () => columnBlocks(all).map((b) => b.key));
  const drags = bothOrders(moving, blocksMoving);
  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    if (moveKey(e) || blockMoveKey(e)) {
      release();
      return;
    }
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const t = e.target as HTMLElement;
    if (!t.hasAttribute("data-switch-row")) return;
    const links = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-switch-row]")].filter((el) => el.closest("[data-folded]") === null);
    const next = rovingIndex(e.key, links.indexOf(t), links.length);
    if (next === null) return;
    e.preventDefault();
    release(); // the focus move scrolls the column: that is the reader's scroll
    links[next].focus();
  };
  // Focus left the list: the open terminal's row is the tab stop again.
  const onBlur = (e: FocusEvent<HTMLElement>): void => {
    if (!e.currentTarget.contains(e.relatedTarget)) setFocusId(null);
  };

  const row = (r: HubRow): ReactElement => {
    const id = r.term.id;
    const att = attention[id];
    const isCurrent = id === currentId;
    return (
      <ColumnRow
        key={id}
        id={id}
        title={r.title}
        word={words.get(id)?.word ?? ""}
        number={numbers.get(id) ?? null}
        icon={icons.get(r.project)?.icon ?? ICON_NAMES[0]}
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
        asks={att?.asks === true}
        finished={att?.finishedUnseen === true}
        full={full}
        folded={r.run === "ended" && !drawn.inSight(r)}
        current={isCurrent}
        beside={id === besideId && !isCurrent}
        tabbable={id === stop}
        movable={r.run !== "ended" && keepsOrder(r)}
        onFocusRow={setFocusId}
        onDisconnect={closeNames.has(id) ? disconnect : null}
        onBeside={currentId === null ? null : openNext}
        disconnectName={closeNames.get(id)}
      />
    );
  };
  const separator = <span className="kb-hubsw__sep kb-hubsw__less" role="separator" data-testid="hub-rail-sep" />;
  const block = ({ key, name, named, rows }: ColumnBlock): ReactElement => {
    const movable = blockOrder.movable(key);
    return (
      <section key={key} className="kb-hubsw__group" data-testid="switch-block" data-block={key} aria-label={name}>
        <div className="kb-hubsw__grouphead kb-hubsw__more" data-block-grip="" draggable={movable || undefined}>
          {named === null ? <ProjectIconMenu project={name} icons={icons} /> : null}
          <h3 className="kb-hubsw__heading" dir="auto" title={name} data-block-head="" tabIndex={movable ? 0 : undefined} aria-keyshortcuts={movable ? ORDER_KEYS : undefined}>
            {name}
          </h3>
          <span className="kb-hubsw__summary" data-testid="switch-group-summary">
            {stats.blocks.get(key)}
          </span>
          <OrderMenu small rows={rows} title={name} />
        </div>
        <ul className="kb-hubsw__list">{rows.map(row)}</ul>
      </section>
    );
  };
  const needs = stats.live.needs;
  const endedText = `Ended (${ended.length})`;

  // Made here and only handed to the clock, so that a tick draws the elapsed times and nothing else.
  const body = (
    <nav className="kb-hubsw" aria-label="Switch terminal" data-testid="hub-switcher">
      <header className="kb-hubsw__head">
        {handle}
        <ScopeChoice rows={all} inside={inside} currentId={currentId} />
        <span className={`kb-hubsw__count${needs > 0 ? " is-needs" : " kb-hubsw__more"}`} data-testid="switch-needs-count" title={`${needs} ${needWord(needs)}`}>
          {needs} <span className="kb-hubsw__count-word">{needWord(needs)}</span>
        </span>
        {blockOrder.standsStill ? (
          <span className="kb-hubsw__more">
            <ByNameMenu />
          </span>
        ) : null}
        {stats.liveCount > 0 ? (
          <div className="kb-hubsw__tally kb-hubsw__more" data-testid="switch-tally">
            <RunTally counts={stats.live} label="Live terminals by state" />
          </div>
        ) : null}
      </header>
      <div
        className="kb-hubsw__scroll"
        data-testid="hub-rail-marks"
        data-fade-top={edges.top ? "" : undefined}
        data-fade-bottom={edges.bottom ? "" : undefined}
        ref={scrollRef}
        onKeyDown={onKeyDown}
        onBlur={onBlur}
        onWheel={release}
        onTouchMove={release}
        {...drags}
        onDragStart={(e) => {
          release(); // what is dropped is looked at where it lands, not at the open terminal's row
          drags.onDragStart(e);
        }}
      >
        {inside.length === 0 ? (
          <p className="kb-hubsw__empty kb-hubsw__more" data-testid="switch-empty">
            {all.length === 0 ? "No terminals yet." : "No terminals in this window."}
          </p>
        ) : null}
        {/* The picture on a row says its project. A named group has none, so a line stands at both ends of it. A row
            is drawn once for its facts, so another scope draws every one anew: their links carry it. */}
        {blocks.map((b, i) => (
          <Fragment key={`${scopeKey(scope)} ${b.key}`}>
            {block(b)}
            {i < blocks.length - 1 && (b.named !== null || blocks[i + 1].named !== null) ? separator : null}
          </Fragment>
        ))}
        {blocks.length > 0 && ended.length > 0 ? separator : null}
        {ended.length > 0 ? (
          <section key={`${scopeKey(scope)} ended`} className="kb-hubsw__ended" data-testid="switch-ended" aria-label="Ended">
            {/* A tab stop of its own. With every ended one in sight already there is nothing to unfold. */}
            {drawn.folded > 0 || endedOpen ? (
              <button
                type="button"
                className="kb-hubsw__endedbtn"
                data-testid="switch-ended-toggle"
                data-rail-ended=""
                aria-expanded={endedOpen}
                aria-label={full ? undefined : `${drawn.folded} ended: show them`}
                title={full ? undefined : `${drawn.folded} ended: show them`}
                onClick={toggleEnded}
              >
                {endedText}
              </button>
            ) : null}
            <ul className="kb-hubsw__list">{ended.map(row)}</ul>
          </section>
        ) : null}
      </div>
      <ColumnFoot rows={all} inside={inside} currentId={currentId} />
      <div className="kb-hubsw__foot">
        <Link className="kb-hubsw__link" to={buildHubUrl({ launch: true, from: currentId })} data-testid="hub-rail-new" aria-label="New session" title="New session">
          <Icon.Plus aria-hidden="true" />
        </Link>
        <Link className="kb-hubsw__link" to={buildHubUrl()} data-testid="hub-rail-all" aria-label="All terminals" title="All terminals">
          <Icon.TerminalHub aria-hidden="true" />
        </Link>
      </div>
    </nav>
  );
  return <ColumnClock>{body}</ColumnClock>;
}
