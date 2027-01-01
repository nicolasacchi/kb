// ELSEWHERE — the sessions that run in no terminal of kb, on the Terminals page: one closed line for those outside
// kb, one for the helpers an agent started inside a terminal. A row leads to the session's page and nothing more:
// kb reads what these sessions report and has no way to type in them, end them or name them.
//
// The Worklog mounts it for a caller without terminals. It loads nothing of the terminal engine, and makes no request
// of its own: the rows are the shared live-status read.

import { useState, type ReactElement } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { describeLive } from "./activity";
import { elsewhereRows, filterLive, helperRows, liveName, liveProject, orderLive, type TermSession } from "./elsewhere";
import { RunBadge } from "./RunBadge";
import { runningNow, runOfLive } from "./runState";
import type { Scope } from "./scopeHere";
import { NO_FILTER, type HubFilter } from "./termHub";
import { useMoveIn } from "./useMoveIn";
import "../../styles/terminalsHub.css";
import "../../styles/terminalsHubPhone.css";
import "./hubActions.css";

/** How many rows show before "N more". */
export const SHOWN = 5;

const NO_TERMS: readonly TermSession[] = [];
const NO_SNOOZES: ReadonlyMap<string, unknown> = new Map();

export function ElsewhereGroup({
  terms = NO_TERMS,
  filter,
  scope = null,
  now,
  phone,
  open = false,
  id,
  everywhere = false,
}: {
  /** The terminals of the caller: a session on one of their rows is not repeated here. */
  terms?: readonly TermSession[];
  filter?: HubFilter;
  /** The project or group that the window is about. */
  scope?: Scope | null;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  phone: boolean;
  /** Open from the start. Without it a list opens by itself only when one of its sessions asks for something. */
  open?: boolean;
  /** The id of the list of sessions outside kb, for a link to it. */
  id?: string;
  /**
   * For a caller without terminals: every session that runs now, in one list. Where each one runs says nothing to
   * someone who has no terminals here, and with terminals off the daemon does not say it.
   */
  everywhere?: boolean;
}): ReactElement {
  const { rows, snoozed = NO_SNOOZES } = useLiveSessions();
  const moveIn = useMoveIn();
  const keep = (list: LiveStatusRow[]): LiveStatusRow[] => (filter === undefined && scope === null ? list : filterLive(list, filter ?? NO_FILTER, scope));
  const first = keep(everywhere ? orderLive(rows.filter((r) => runningNow(r) || r.place !== undefined)) : elsewhereRows(rows, terms));
  const helpers = everywhere ? [] : keep(helperRows(rows, terms));
  const n = helpers.length;
  const shared = { now, phone, snoozed, startOpen: open };
  return (
    <>
      <SessionList
        {...shared}
        rows={first}
        id={id}
        testId="hub-elsewhere"
        title={everywhere ? `Running now (${first.length})` : `Running outside kb (${first.length})`}
        hint={
          everywhere
            ? "kb shows the state of these sessions but cannot type in them."
            : moveIn
              ? "These sessions run outside kb. Open one to see it or move it here."
              : "These sessions run outside kb. kb shows their state but cannot type in them."
        }
      />
      <SessionList
        {...shared}
        rows={helpers}
        testId="hub-helpers"
        title={n === 1 ? "1 helper inside your terminals" : `${n} helpers inside your terminals`}
        hint="Started by an agent in one of your terminals."
      />
    </>
  );
}

/** Draws nothing without a row, and still remembers what the operator chose for when one comes back. */
function SessionList({
  rows,
  id,
  testId,
  title,
  hint,
  now,
  phone,
  snoozed,
  startOpen,
}: {
  rows: readonly LiveStatusRow[];
  id?: string;
  testId: string;
  title: string;
  hint: string;
  now: number;
  phone: boolean;
  snoozed: ReadonlyMap<string, unknown>;
  startOpen: boolean;
}): ReactElement | null {
  // The operator's own choice stands until the page is left. Once a question has opened the list it stays open when
  // that question is answered: nothing closes under a reader.
  const [chosen, setChosen] = useState<boolean | null>(null);
  const [asked, setAsked] = useState(false);
  const [all, setAll] = useState(false);
  const asks = rows.some((r) => runOfLive(r) === "needs" && !snoozed.has(r.session_id));
  if (asks && !asked) setAsked(true);
  const open = chosen ?? (startOpen || asked || asks);
  if (rows.length === 0) return null;
  const more = rows.length - SHOWN;
  const shown = all || more <= 0 ? rows : rows.slice(0, SHOWN);
  return (
    <details className="kb-hub__ended" id={id} data-testid={testId} open={open}>
      <summary
        onClick={(e) => {
          // React holds `open`, so the browser must not turn it as well. Enter and Space arrive here as a click.
          e.preventDefault();
          setChosen(!open);
        }}
      >
        {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
        <span>{title}</span>
      </summary>
      <p className="kb-hub__note">{hint}</p>
      <ul className="kb-hub__list">
        {shown.map((r) => (
          <SessionItem key={r.session_id} row={r} now={now} phone={phone} />
        ))}
      </ul>
      {more > 0 && !all ? (
        <button type="button" className="kb-hub__clear kb-hub__showall" data-testid={`${testId}-more`} onClick={() => setAll(true)}>
          {more} more
        </button>
      ) : null}
    </details>
  );
}

/** Named by its content, like a terminal's row: what is read is what is shown. */
function SessionItem({ row, now, phone }: { row: LiveStatusRow; now: number; phone: boolean }): ReactElement {
  const run = runOfLive(row);
  const { headline, since } = describeLive(row, run);
  const project = liveProject(row);
  const here = useLocation();
  return (
    <li className={`kb-hub__item${phone ? " kb-hub__item--phone" : ""}`} data-testid="elsewhere-item" data-run={run}>
      <Link
        className="kb-hub__row"
        to={`/sessions/${encodeURIComponent(row.session_id)}`}
        // The page's own back link returns here.
        state={{ from: here.pathname + here.search }}
        data-testid="elsewhere-row"
        data-session={row.session_id}
        data-run={run}
      >
        <span className="kb-hub__nameline">
          <span className="kb-hub__name" dir="auto">
            {liveName(row)}
          </span>
        </span>
        <span className="kb-hub__line2">
          <RunBadge run={run} since={since} now={now} />
          <span className="kb-hub__headline" dir="auto">
            {headline}
          </span>
        </span>
        <span className="kb-hub__facts">
          {project === null ? null : (
            <span className="kb-hub__fact" data-fact="folder">
              <span className="kb-hub__fact-clip" dir="auto">
                {project}
              </span>
            </span>
          )}
          <span className="kb-hub__fact">{row.harness}</span>
        </span>
      </Link>
    </li>
  );
}
