// One terminal in the left column, at every width: a link to its terminal. On its first line the picture of its
// project, its number and its state; on the second its name, or one short word of it where the name has no room. What
// else there is to say is in the row as well, and the style sheet shows it when the column is wide enough
// (`columnLevels.ts`, `hubSwitcher.css`), so a drag of the column's edge draws no row again.
//
// While the column is not large the row's name for assistive tech is written out (`railMarkName`), since what is on
// show does not say it; in the large one its content does.

import { memo, type CSSProperties, type FocusEvent, type MouseEvent, type ReactElement } from "react";
import { Link, useLocation, type LinkProps } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { Meter, toneForContext } from "../charts";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen } from "../focusIntent";
import { ORDER_KEYS } from "../order/useRowOrder";
import { usePeekTrigger } from "../peek";
import { AttentionMarks } from "./AttentionMarks";
import { titleAmongOthers } from "./autoName";
import { ColumnAge } from "./columnClock";
import { ProjectIcon } from "./ProjectIcon";
import { projectHue, type ProjectIconName } from "./projectIcons";
import { opensHere, railMarkName } from "./railModel";
import { RunBadge } from "./RunBadge";
import type { RunState } from "./runState";
import { buildHubUrl, switchNavOptions, type HubTier } from "./termHub";

/**
 * The row's link. The router state it navigates with is read here and not in the row: a switch changes it for every
 * row, and a link is drawn again at every change of address anyway. It is the from-hub marker one deeper for a switch,
 * and the location's own state, unchanged, for the open terminal (a link to the current URL replaces the entry, so a
 * deeper marker there would count a history entry that was never pushed).
 */
function RowLink({ current, ...link }: LinkProps & { current: boolean }): ReactElement {
  const state = useLocation().state as unknown;
  return <Link {...link} state={current ? state : switchNavOptions(state).state} />;
}

/**
 * Primitives only (plus references that never change), so a memoised row re-renders when ITS terminal changes. Nothing
 * here tells the time or the address: a tick of the clock and a switch between two others leave the row as it is.
 */
interface ColumnRowProps {
  id: string;
  title: string;
  /** The one word for the narrowest column. */
  word: string;
  /** Its number in the list that Alt+J opens; null from the tenth on. */
  number: number | null;
  icon: ProjectIconName;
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
  asks: boolean;
  finished: boolean;
  /** The column shows everything. */
  full: boolean;
  /** An ended one that is not on show. */
  folded: boolean;
  current: boolean;
  /** The other terminal of the page, beside the current one. */
  beside: boolean;
  tabbable: boolean;
  /** It can be moved in its group. */
  movable: boolean;
  onFocusRow: (id: string) => void;
  /** This tab holds it, with others: let go of its terminal. Null for every other row. */
  onDisconnect: ((id: string) => void) | null;
  /** Open it beside the active terminal. Null where no terminal is open. */
  onBeside: ((e: MouseEvent, id: string) => void) | null;
  /** What that control is called: no two rows share it. */
  disconnectName?: string;
}

export const ColumnRow = memo(function ColumnRow(p: ColumnRowProps): ReactElement {
  const { id, title, run, project, harness, current, beside } = p;
  const peek = usePeekTrigger(id, { disabled: current, side: "right" });
  const pct = p.contextPct === null ? null : Math.round(p.contextPct);
  // An unknown fact (a terminal that does not answer may have no harness) is left out, separator and all.
  const meta = [harness, p.fullScreen ? "own screen" : "", p.ways].filter((s) => s !== "").join(" \u00b7 ");
  const canBeside = p.onBeside !== null && !current && !beside;
  // One class per control: the lines beside them keep clear.
  const cls = `kb-hubsw__item${p.onDisconnect === null ? "" : " kb-hubsw__item--open"}${canBeside ? " kb-hubsw__item--beside" : ""}`;
  return (
    <li className={cls} data-folded={p.folded ? "" : undefined}>
      <RowLink
        className="kb-hubsw__row"
        current={current}
        to={buildHubUrl({ id })}
        data-testid="switch-row"
        data-switch-row=""
        data-term={id}
        data-tier={p.tier}
        data-run={run}
        data-beside={beside ? "" : undefined}
        style={{ "--hubsw-hue": projectHue(project) } as CSSProperties}
        aria-current={current ? "page" : undefined}
        aria-label={p.full ? undefined : railMarkName({ title, run, project, asks: p.asks, finished: p.finished, onPage: beside })}
        aria-keyshortcuts={p.movable ? ORDER_KEYS : undefined}
        tabIndex={p.tabbable ? 0 : -1}
        {...peek}
        onFocus={(e: FocusEvent<HTMLAnchorElement>) => {
          p.onFocusRow(id);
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
        {/* The name is first for who hears the row; the style sheet draws the line of the state above it. */}
        <span className="kb-hubsw__name" dir="auto">
          {title}
        </span>
        <span className="kb-hubsw__word" data-testid="switch-word" aria-hidden="true" dir="auto">
          {p.word}
        </span>
        <span className="kb-hubsw__first">
          <span className="kb-hubsw__icon" aria-hidden="true">
            <ProjectIcon icon={p.icon} />
          </span>
          {p.number === null ? null : (
            <span className="kb-hubsw__number" data-testid="switch-number" aria-hidden="true">
              {p.number}
            </span>
          )}
          <RunBadge className="kb-hubsw__state" run={run} age={<ColumnAge since={p.since} />} />
          <span className="kb-hubsw__project" dir="auto">
            {project}
          </span>
          {p.pinned ? (
            <span className="kb-hubsw__pin kb-hubsw__more" data-testid="switch-pin">
              <StateMark state="pinned" />
            </span>
          ) : null}
        </span>
        {p.asks || p.finished ? (
          <span className="kb-hubsw__dot kb-hubsw__less" data-kind={p.asks ? "asks" : "finished"} data-testid="hub-rail-dot" aria-hidden="true" />
        ) : null}
        <span className="kb-hubsw__marks kb-hubsw__more">
          <AttentionMarks termId={id} />
          {beside ? (
            <span className="kb-hubsw__onpage" data-testid="switch-on-page">
              on this page
            </span>
          ) : null}
        </span>
        <span className="kb-hubsw__line kb-hubsw__more" data-testid="switch-headline" dir="auto">
          {p.headline}
        </span>
        {meta === "" ? null : <span className="kb-hubsw__meta kb-hubsw__more">{meta}</span>}
        {p.cameFrom === "" ? null : (
          <span className="kb-hubsw__meta kb-hubsw__more" data-testid="ways-line" dir="auto">
            {p.cameFrom}
          </span>
        )}
        {pct !== null ? (
          <span className="kb-hubsw__ctx kb-hubsw__more" data-testid="switch-context">
            <Meter value={p.contextPct} label={`Context ${pct}%`} tone={toneForContext(p.contextPct)} />
            <span className="kb-hubsw__ctx-text" aria-hidden="true">
              Context {pct}%
            </span>
          </span>
        ) : null}
      </RowLink>
      {/* Beside the link, never in it, and always drawn in the large column. It is the tab stop after its own row, so
          Tab from a focused row reaches it and the list stays one stop for every other row. */}
      {p.onDisconnect !== null ? (
        <button
          type="button"
          className="kb-hubsw__close kb-hubsw__more"
          data-testid="switch-disconnect"
          aria-label={p.disconnectName}
          title="Disconnect. The terminal keeps running."
          tabIndex={p.tabbable ? 0 : -1}
          onFocus={() => p.onFocusRow(id)}
          onClick={() => p.onDisconnect?.(id)}
        >
          <Icon.X aria-hidden="true" />
        </button>
      ) : null}
      {canBeside ? (
        <button
          type="button"
          className="kb-hubsw__close kb-hubsw__close--beside kb-hubsw__more"
          data-testid="switch-beside"
          aria-label={`Open ${titleAmongOthers({ title, project, harness })} beside`}
          title="Open beside"
          tabIndex={p.tabbable ? 0 : -1}
          onFocus={() => p.onFocusRow(id)}
          onClick={(e) => p.onBeside?.(e, id)}
        >
          <Icon.SplitView aria-hidden="true" />
        </button>
      ) : null}
    </li>
  );
});
