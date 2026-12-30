// BOARDCOLS - the Dispatch board's Columns layout: the derived act states grouped into five columns
// (`columnOf`), each card showing who -> whom, the kind and how long the act has been in its state.
// The Waiting column renders the SAME consent cards the List view's Needs-you section does (ConsentCard:
// approve / edit / deny / expiry countdown), so a tap behaves identically in both layouts. Age text derives
// from the route's one `now`; no card owns a timer. Everything is surfaced, never scored.

import { useState } from "react";
import type { DispatchAct } from "../../api/dispatch";
import type { DispatchActions } from "../../hooks/useDispatchActions";
import type { KeysEntry } from "../../hooks/useKeysOffers";
import {
  COLUMNS,
  columnOf,
  isBoardRow,
  isPending,
  stateAgeText,
  stateTone,
  targetText,
  type ColumnId,
  type RuleForm,
} from "../../lib/dispatchBoard";
import { ConsentCard } from "./NeedsYou";
import { KeysCard } from "./KeysCard";
import { SenderChip } from "./SenderChip";

export interface BoardColumnsProps {
  /** The filtered acts (every column but Waiting reads these). */
  acts: DispatchAct[];
  /** The pending acts, oldest first, never filtered (the Needs-you rule). */
  needs: DispatchAct[];
  canAct: boolean;
  actions: DispatchActions;
  now: number;
  onApprove: (id: string, text?: string) => void;
  onDeny: (id: string) => void;
  onAlwaysAllow?: (form: RuleForm, actId: string) => void;
  ruleMadeFor?: string;
  keys?: KeysEntry[];
  /** `?act=d-N`: on a phone (one visible column) the column holding this act opens first. */
  focusAct?: string;
}

function Card({ a, now }: { a: DispatchAct; now: number }) {
  return (
    <li className="kb-dispatch__card" data-testid="dispatch-card" data-act-id={a.id} data-state={a.state}>
      <span className="kb-dispatch__card-head">
        <span className="kb-dispatch__id">{a.id}</span>
        <span className="kb-dispatch__verb">{a.kind}</span>
        <span
          className={`kb-dispatch__state kb-dispatch__state--${stateTone(a.state)}`}
          data-testid="dispatch-state"
          data-state={a.state}
        >
          {a.state}
          {a.unconfirmed ? " (unconfirmed)" : ""}
        </span>
      </span>
      <span className="kb-dispatch__card-route">
        <SenderChip act={a} />
        <span className="kb-dispatch__arrow" aria-hidden="true">
          -&gt;
        </span>
        <span className="kb-dispatch__target">{targetText(a)}</span>
      </span>
      <span className="kb-dispatch__age" data-testid="dispatch-card-age">
        {stateAgeText(a, now)}
      </span>
    </li>
  );
}

export function BoardColumns({
  acts,
  needs,
  canAct,
  actions,
  now,
  onApprove,
  onDeny,
  onAlwaysAllow,
  ruleMadeFor,
  keys,
  focusAct,
}: BoardColumnsProps) {
  const [picked, setPicked] = useState<ColumnId | null>(null);
  const byColumn = new Map<ColumnId, DispatchAct[]>(COLUMNS.map((c) => [c.id, []]));
  for (const a of acts) {
    if (!isBoardRow(a)) continue;
    // A pending act that can be released is shown by its consent card, once, in Waiting.
    if (isPending(a)) continue;
    byColumn.get(columnOf(a.state))?.push(a);
  }
  const keyCount = keys?.length ?? 0;
  const count = (id: ColumnId) =>
    (byColumn.get(id)?.length ?? 0) + (id === "waiting" ? needs.length + keyCount : 0);
  const fallback = COLUMNS.find((c) => count(c.id) > 0)?.id ?? "waiting";
  // The column holding the focused act: Waiting for a pending act (its consent card), else the act's state column.
  const focused: ColumnId | undefined =
    focusAct === undefined
      ? undefined
      : needs.some((a) => a.id === focusAct)
        ? "waiting"
        : (() => {
            const hit = acts.find((a) => a.id === focusAct && isBoardRow(a));
            return hit === undefined ? undefined : columnOf(hit.state);
          })();
  const active = picked ?? focused ?? fallback;

  return (
    <div className="kb-dispatch__columns" data-testid="dispatch-columns" data-active={active}>
      <div className="kb-dispatch__col-tabs" role="tablist" aria-label="Act state">
        {COLUMNS.map((c) => (
          <button
            key={c.id}
            type="button"
            role="tab"
            className="kb-dispatch__col-tab"
            id={`dispatch-tab-btn-${c.id}`}
            aria-selected={active === c.id}
            aria-controls={`dispatch-col-${c.id}`}
            data-testid={`dispatch-tab-${c.id}`}
            onClick={() => setPicked(c.id)}
          >
            {c.label} <span className="kb-dispatch__count">{count(c.id)}</span>
          </button>
        ))}
      </div>
      {COLUMNS.map((c) => (
        <section
          key={c.id}
          className="kb-dispatch__col"
          id={`dispatch-col-${c.id}`}
          role="tabpanel"
          aria-labelledby={`dispatch-tab-btn-${c.id}`}
          data-testid={`dispatch-col-${c.id}`}
          data-active={active === c.id ? "true" : "false"}
          aria-label={c.label}
        >
          <h3 className="kb-dispatch__col-h">
            {c.label} <span className="kb-dispatch__count">{count(c.id)}</span>
          </h3>
          {count(c.id) === 0 ? (
            <p className="kb-dispatch__quiet">Nothing here.</p>
          ) : (
            <ul className="kb-dispatch__col-list">
              {c.id === "waiting" &&
                needs.map((a) => (
                  <ConsentCard
                    key={a.id}
                    a={a}
                    canAct={canAct}
                    actions={actions}
                    onApprove={onApprove}
                    onDeny={onDeny}
                    onAlwaysAllow={onAlwaysAllow}
                    ruleMadeFor={ruleMadeFor}
                    now={now}
                  />
                ))}
              {c.id === "waiting" &&
                keys?.map((k) => (
                  <KeysCard
                    key={`keys:${k.offer.session_id}`}
                    offer={k.offer}
                    name={k.name}
                    summary={k.summary}
                    row={k.row}
                    canAct={canAct}
                    actions={actions}
                  />
                ))}
              {(byColumn.get(c.id) ?? []).map((a) => <Card key={a.id} a={a} now={now} />)}
            </ul>
          )}
        </section>
      ))}
    </div>
  );
}

export default BoardColumns;
