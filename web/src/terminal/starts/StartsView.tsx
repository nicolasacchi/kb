// The launcher's first view: the operator's projects, each one press away from a
// new session. The large part of a row starts it as the row says, `Change` opens
// the form with the row filled in, and the line under it leads to the project's
// last session: to its terminal, or on with it. Saved launches stand above the
// list, New project and the older sessions below it.
//
// The view only shows and reports presses. What a row says and starts is
// startsModel.ts; the request, the guards' clock and the focus are the dialog's.
// Each list is one tab stop: the arrows move between its rows, Tab goes on to the
// row's other buttons.

import { useId, useState, type KeyboardEvent, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { focusOnOpen, pressOf, type Press } from "../focusIntent";
import { buildHubUrl, FROM_HUB_STATE } from "../hub/termHub";
import { ignoreHeldPress } from "../pressGuards";
import type { TermStartLast } from "./startsApi";
import { searchRows, type StartRow, type StartRows } from "./startsModel";
import "./starts.css";

interface RowActs {
  /** Nothing can start now: a launch is under way, or there is no room for another terminal. */
  idle: boolean;
  /** Whether a click was meant for what it hit (rowGuards.ts). */
  counts: (e: MouseEvent) => boolean;
  onStart: (row: StartRow, press: Press) => void;
  onGoOn: (row: StartRow, last: TermStartLast, press: Press) => void;
  onChange: (row: StartRow) => void;
}

function StartList({ rows, label, acts }: { rows: readonly StartRow[]; label: string; acts: RowActs }): ReactElement {
  const { idle, counts, onStart, onGoOn, onChange } = acts;
  const [cursor, setCursor] = useState<string | null>(null);
  const stop = rovingStop(
    rows.map((r) => r.id),
    cursor,
    null,
  );
  const baseId = useId();
  const walk = (e: KeyboardEvent<HTMLUListElement>): void => {
    if (e.altKey || e.ctrlKey || e.metaKey) return;
    const starts = [...e.currentTarget.querySelectorAll<HTMLElement>("[data-start]")];
    const at = starts.findIndex((s) => s.closest("li")?.contains(document.activeElement));
    const to = rovingIndex(e.key, at, starts.length);
    if (to === null) return;
    e.preventDefault();
    starts[to].focus();
  };
  return (
    <ul className="kb-launch__rows kb-starts__rows" aria-label={label} onKeyDown={walk}>
      {rows.map((r, i) => {
        const tabIndex = r.id === stop ? 0 : -1;
        const { next } = r;
        return (
          <li key={r.id} className="kb-start" onFocus={() => setCursor(r.id)}>
            <button
              type="button"
              className="kb-launch__row kb-start__go"
              data-testid="launch-start-row"
              data-start=""
              data-project={r.id}
              tabIndex={tabIndex}
              aria-label={`New session in ${r.name}, ${launchHarnessLabel(r.harness)}`}
              aria-describedby={`${baseId}-${i}`}
              aria-disabled={!idle}
              onClick={(e) => {
                if (idle && counts(e)) onStart(r, pressOf(e));
              }}
            >
              <span className="kb-launch__row-title" dir="auto">
                {r.name}
              </span>
              <span id={`${baseId}-${i}`} className="kb-launch__row-meta">
                <Icon.Terminal aria-hidden="true" />
                <span>{r.meta}</span>
              </span>
              <code className="kb-launch__row-cwd">{r.folder}</code>
            </button>
            {next !== null &&
              (next.kind === "open" ? (
                <Link
                  className="kb-start__next"
                  data-testid="launch-start-open"
                  data-project={r.id}
                  to={buildHubUrl({ id: next.term })}
                  state={FROM_HUB_STATE}
                  tabIndex={tabIndex}
                  onClick={(e) => focusOnOpen(e, next.term)}
                >
                  <span className="kb-start__nexttext" dir="auto">
                    Open: {next.name}
                  </span>
                  <Icon.Arrow aria-hidden="true" />
                </Link>
              ) : (
                <button
                  type="button"
                  className="kb-start__next"
                  data-testid="launch-start-goon"
                  data-project={r.id}
                  tabIndex={tabIndex}
                  aria-label={`Go on with ${next.last.name} in ${r.name}`}
                  aria-disabled={!idle}
                  onClick={(e) => {
                    if (idle && counts(e)) onGoOn(r, next.last, pressOf(e));
                  }}
                >
                  <span className="kb-start__nexttext" dir="auto">
                    Go on: {next.label}
                  </span>
                  <Icon.Arrow aria-hidden="true" />
                </button>
              ))}
            <button
              type="button"
              className="kb-launch__btn kb-start__change"
              data-testid="launch-start-change"
              data-project={r.id}
              tabIndex={tabIndex}
              aria-label={`Change before starting: ${r.name}`}
              onClick={() => onChange(r)}
            >
              Change
            </button>
          </li>
        );
      })}
    </ul>
  );
}

/** What stands at the foot of the view, also while the projects are on their way. */
export function StartsFoot({ onNew, onOlder }: { onNew: () => void; onOlder: () => void }): ReactElement {
  return (
    <div className="kb-starts__foot">
      <button type="button" className="kb-launch__btn kb-starts__door" data-testid="launch-start-new" onClick={onNew}>
        <Icon.Plus aria-hidden="true" />
        New project
      </button>
      <OlderButton onClick={onOlder} />
    </div>
  );
}

export function OlderButton({ onClick }: { onClick: () => void }): ReactElement {
  return (
    <button type="button" className="kb-launch__btn kb-starts__door" data-testid="launch-start-older" onClick={onClick}>
      <Icon.Clock aria-hidden="true" />
      Older sessions
    </button>
  );
}

export interface StartsViewProps extends RowActs {
  rows: StartRows;
  /** The full list with its search field, instead of the short one. */
  all: boolean;
  onAll: (all: boolean) => void;
  query: string;
  onQuery: (query: string) => void;
  /** The saved launches. */
  saved: ReactNode;
  /** What the last press came to. */
  notes: ReactNode;
  onNew: () => void;
  onOlder: () => void;
}

export function StartsView({ rows, all, onAll, query, onQuery, saved, notes, onNew, onOlder, ...acts }: StartsViewProps): ReactElement {
  const titleId = useId();
  const { door, short } = rows;
  const found = all ? searchRows(rows.all, query) : short;
  const more = rows.all.length > short.length + (door === null ? 0 : 1);
  return (
    <div className="kb-starts" data-testid="launch-starts" onKeyDownCapture={ignoreHeldPress}>
      {!all && door !== null && <StartList rows={[door]} label="This project" acts={acts} />}
      {!all && saved}
      <section className="kb-starts__list" aria-labelledby={titleId}>
        <div className="kb-starts__head">
          <h3 id={titleId} className="kb-saved__title">
            {all ? "All projects" : "Your projects"}
          </h3>
          {all && (
            <button type="button" className="kb-launch__btn" data-testid="launch-start-fewer" onClick={() => onAll(false)}>
              Fewer
            </button>
          )}
        </div>
        {all && (
          <input
            type="search"
            className="kb-launch__search"
            data-testid="launch-start-search"
            aria-label="Find a project"
            placeholder="Find a project"
            autoCapitalize="off"
            autoCorrect="off"
            spellCheck={false}
            value={query}
            onChange={(e) => onQuery(e.target.value)}
          />
        )}
        {all && found.length === 0 && (
          <p role="status" className="kb-launch__empty">
            No project with that name.
          </p>
        )}
        {found.length > 0 && <StartList rows={found} label={all ? "All projects" : "Your projects"} acts={acts} />}
        {!all && more && (
          <button
            type="button"
            className="kb-launch__btn kb-starts__all"
            data-testid="launch-start-all"
            onClick={() => onAll(true)}
          >
            {`All projects (${rows.all.length})`}
          </button>
        )}
      </section>
      {notes}
      <StartsFoot onNew={onNew} onOlder={onOlder} />
    </div>
  );
}
