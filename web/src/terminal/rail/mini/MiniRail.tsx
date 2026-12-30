// TERMUI — the right rail shrunk to a 44 px strip that still informs: this
// terminal's run state (mark, word, time in state), context use as a ring, the
// cost, background work, and every rail tab as an icon with the badge the full
// tab shows. No tab body is mounted here (tab bodies fetch); a tab icon brings
// the full rail back on that tab.
//
// Data: the terminal's own row from the shared hub join (`useSwitchRows`, the
// `["terms"]` and live-status caches only). Nothing is fetched here and no
// terminal bytes are read.

import { useMemo, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { useNowTick } from "../../../hooks/useNowTick";
import { relativeAge } from "../../../lib/time";
import { RingGauge } from "../../charts";
import { useJustAttached } from "../../files/justAttachedStore";
import { useSwitchRows } from "../../hub/useSwitchRows";
import { useTermRail } from "../context";
import type { RailTab, RailTabId } from "../registry";
import { miniModel, type MiniState } from "./miniModel";
// The state block wears the run-state pill's class: its colours are that stylesheet's measured recipe.
import "../../hub/runBadge.css";
import "./miniRail.css";

export interface MiniRailProps {
  /** The element the "Hide panels" / "Show panels" toggle controls. */
  id?: string;
  tabs: readonly RailTab[];
  /** The shell's one glyph per tab (the map lives with the full tab strip). */
  tabIcon: (id: RailTabId) => ReactElement;
  /** Bring the full rail back on this tab. */
  onOpenTab: (id: RailTabId) => void;
  onExpand: () => void;
  onHide: () => void;
  /** The needs-you jump: the full rail on Conversation, focused on the pending request. */
  onJump: () => void;
}

const NO_BADGE = (): number | undefined => undefined;

function StateBlock({ state, now, onJump }: { state: MiniState; now: number; onJump: () => void }): ReactElement {
  const age = state.since === null ? "" : relativeAge(state.since, now);
  const body = (
    <>
      <span className="kb-minirail__mark" aria-hidden="true">
        <StateMark state={state.run} size="lg" />
      </span>
      <span className="kb-minirail__word">{state.word}</span>
      {age !== "" ? <span className="kb-minirail__age">{age}</span> : null}
    </>
  );
  if (!state.needs) {
    return (
      <div className="kb-runbadge kb-minirail__state" data-testid="mini-state" data-run={state.run}>
        {body}
      </div>
    );
  }
  return (
    <button
      type="button"
      className="kb-runbadge kb-minirail__state kb-minirail__state--jump"
      data-testid="mini-state"
      data-run={state.run}
      aria-label={`Go to the request: ${state.word}${age !== "" ? `, ${age}` : ""}`}
      title="Go to the request"
      onClick={onJump}
    >
      {body}
    </button>
  );
}

/** One tab icon. Its own component so the tab's badge hook runs in a stable order (as the full strip's tab does). */
function MiniTab({ t, icon, onOpen }: { t: RailTab; icon: ReactElement; onOpen: (id: RailTabId) => void }): ReactElement {
  const live = (t.useBadge ?? NO_BADGE)();
  const n = t.useBadge ? live : t.badge;
  const pending = n !== undefined && n > 0;
  const { termId } = useTermRail();
  // Files has a mark while the picture that was just attached was not seen there.
  const fresh = useJustAttached(termId) !== null && t.id === "files";
  return (
    <button
      type="button"
      className="kb-minirail__btn"
      data-testid={`mini-tab-${t.id}`}
      aria-label={`Open ${t.label}${pending ? `, ${n} pending` : ""}${fresh ? ", a picture was just attached" : ""}`}
      title={t.label}
      onClick={() => onOpen(t.id)}
    >
      <span className="kb-minirail__icon">
        {icon}
        {pending ? (
          <span className="kb-minirail__badge" data-testid={`mini-badge-${t.id}`}>
            {n}
          </span>
        ) : null}
        {fresh ? <span className="kb-minirail__fresh" data-testid="mini-fresh" aria-hidden="true" /> : null}
      </span>
    </button>
  );
}

export function MiniRail({ id, tabs, tabIcon, onOpenTab, onExpand, onHide, onJump }: MiniRailProps): ReactElement {
  const { termId } = useTermRail();
  const rows = useSwitchRows();
  const model = useMemo(() => miniModel(rows.find((r) => r.term.id === termId)), [rows, termId]);
  const now = useNowTick(30_000);
  return (
    <aside className="kb-termshell__mini" id={id} data-testid="term-rail-mini" aria-label="Terminal panels, compact">
      <div className="kb-minirail__scroll">
        <button
          type="button"
          className="kb-minirail__btn kb-minirail__expand"
          data-testid="term-rail-expand"
          aria-label="Expand panels"
          title="Expand panels"
          onClick={onExpand}
        >
          <Icon.ArrowLeft aria-hidden="true" />
        </button>
        {model ? (
          <>
            <StateBlock state={model.state} now={now} onJump={onJump} />
            {model.context ? (
              <span className="kb-minirail__fact" data-testid="mini-context" title={model.context.label}>
                <RingGauge value={model.context.pct} size={32} label={model.context.label} tone={model.context.tone}>
                  {model.context.pct}
                </RingGauge>
              </span>
            ) : null}
            {model.cost ? (
              <span className="kb-minirail__fact" role="img" data-testid="mini-cost" aria-label={model.cost.label} title={model.cost.label}>
                {model.cost.text}
              </span>
            ) : null}
            {model.background ? (
              <span
                className="kb-minirail__fact kb-minirail__fact--row"
                role="img"
                data-testid="mini-background"
                aria-label={model.background.label}
                title={model.background.label}
              >
                <Icon.Layers aria-hidden="true" />
                <span>{model.background.count}</span>
              </span>
            ) : null}
          </>
        ) : null}
        <div className="kb-minirail__tabs" role="group" aria-label="Open a panel">
          {tabs.map((t) => (
            <MiniTab key={t.id} t={t} icon={tabIcon(t.id)} onOpen={onOpenTab} />
          ))}
        </div>
        <button
          type="button"
          className="kb-minirail__btn kb-minirail__btn--quiet kb-minirail__hide"
          data-testid="term-rail-hide"
          aria-label="Hide panels"
          title="Hide panels"
          onClick={onHide}
        >
          <Icon.X aria-hidden="true" />
        </button>
      </div>
    </aside>
  );
}
