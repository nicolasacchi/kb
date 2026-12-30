// TERMUI — the right rail shrunk to a 44 px strip that still informs: this
// terminal's run state (mark, word, time in state), context use as a ring, the
// cost, background work, and every rail tab as an icon with the badge the full
// tab shows. No tab body is mounted here (tab bodies fetch); a tab icon brings
// the full rail back on that tab.
//
// Data: the terminal's own row from the shared hub join (`useSwitchRows`, the
// `["terms"]` and live-status caches only); only while the agent asks, the reads the
// bar makes too. No terminal bytes are read.

import { useMemo, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { PanelMini, type PanelTab } from "@kb/ui/SidePanel";
import { StateMark } from "@kb/ui/StateMark";
import type { LiveStatusRow } from "../../../api/sessions";
import { useConversation } from "../../../hooks/useConversation";
import { useBoardAsk } from "../../../hooks/useDispatch";
import { useNowTick } from "../../../hooks/useNowTick";
import { rowRequest } from "../../../lib/liveRowWire";
import { relativeAge } from "../../../lib/time";
import { RingGauge } from "../../charts";
import { useJustAttached } from "../../files/justAttachedStore";
import { useSwitchRows } from "../../hub/useSwitchRows";
import { UNSURE_WORDS } from "../../needs/askFacts";
import { deriveNeeds } from "../../needs/needsYou";
import { useAskJump } from "../../needs/useAskJump";
import { useTermRail } from "../context";
import type { RailTabId } from "../registry";
import { miniModel, type MiniState } from "./miniModel";
// The state block wears the run-state pill's class: its colours are that stylesheet's measured recipe.
import "../../hub/runBadge.css";
import "./miniRail.css";

export interface MiniRailProps {
  /** The element the "Hide panels" / "Show panels" toggle controls. */
  id?: string;
  tabs: readonly PanelTab<RailTabId>[];
  /** Bring the full rail back on this tab. */
  onOpenTab: (id: RailTabId) => void;
  onExpand: () => void;
  onHide: () => void;
  /** The full rail on Conversation, on the turn that asks: only while a capture holds it. */
  onJump: () => void;
}

function StateBody({ state, now }: { state: MiniState; now: number }): ReactElement {
  const age = state.since === null ? "" : relativeAge(state.since, now);
  return (
    <>
      <span className="kb-minirail__mark" aria-hidden="true">
        <StateMark state={state.run} size="lg" />
      </span>
      <span className="kb-minirail__word">{state.word}</span>
      {age !== "" ? <span className="kb-minirail__age">{age}</span> : null}
    </>
  );
}

function StateBlock({ state, now }: { state: MiniState; now: number }): ReactElement {
  return (
    <div className="kb-runbadge kb-minirail__state" data-testid="mini-state" data-run={state.run}>
      <StateBody state={state} now={now} />
    </div>
  );
}

/** The block while the agent asks: the way to the question, by the same rules as the bar (`useAskJump`). */
function AskBlock({ state, now, live, termId, onJump }: { state: MiniState; now: number; live: LiveStatusRow; termId: string; onJump: () => void }): ReactElement {
  const sid = live.session_id;
  const needs = deriveNeeds(live, useConversation(sid).data);
  const boardAct = useBoardAsk(sid, rowRequest(live)?.kind);
  const jump = useAskJump({ termId, sid, boardAct, phone: false, toConversation: onJump });
  const place = boardAct !== null ? "board" : needs?.source === "capture" && !needs.unsure ? "conversation" : "terminal";
  const age = state.since === null ? "" : relativeAge(state.since, now);
  const what = needs?.unsure ? "Look at the terminal" : place === "board" ? "Answer on Dispatch" : "Go to the request";
  return (
    <button
      type="button"
      className="kb-runbadge kb-minirail__state kb-minirail__state--jump"
      data-testid="mini-state"
      data-run={state.run}
      aria-label={`${what}: ${needs?.unsure ? UNSURE_WORDS : state.word}${age !== "" ? `, ${age}` : ""}`}
      title={what}
      {...(jump.busy === null ? {} : { "aria-disabled": true, "aria-busy": true })}
      onClick={(e) => jump.go(e, place)}
    >
      <StateBody state={state} now={now} />
    </button>
  );
}

const FRESH: NonNullable<PanelTab<RailTabId>["mark"]> = { tone: "new", text: "a picture was just attached", attrs: { "data-testid": "mini-fresh" } };

export function MiniRail({ id, tabs, onOpenTab, onExpand, onHide, onJump }: MiniRailProps): ReactElement {
  const { termId } = useTermRail();
  const rows = useSwitchRows();
  const own = rows.find((r) => r.term.id === termId);
  const model = useMemo(() => miniModel(own), [own]);
  const now = useNowTick(30_000);
  // Files has a mark while the picture that was just attached was not seen there.
  const fresh = useJustAttached(termId) !== null;
  const shown = useMemo(() => (fresh ? tabs.map((t) => (t.id === "files" ? { ...t, mark: FRESH } : t)) : tabs), [tabs, fresh]);
  const top = model ? (
    <>
      {model.state.needs && own?.live ? (
        <AskBlock key={own.live.session_id} state={model.state} now={now} live={own.live} termId={termId} onJump={onJump} />
      ) : (
        <StateBlock state={model.state} now={now} />
      )}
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
  ) : null;
  return (
    <PanelMini
      id={id}
      className="kb-termshell__mini"
      label="Terminal panels, compact"
      tabs={shown}
      onOpenTab={onOpenTab}
      onExpand={onExpand}
      onHide={onHide}
      top={top}
      attrs={{ "data-testid": "term-rail-mini" }}
      expandAttrs={{ "data-testid": "term-rail-expand" }}
      hideAttrs={{ "data-testid": "term-rail-hide" }}
      tabAttrs={(t) => ({ "data-testid": `mini-tab-${t.id}` })}
      badgeAttrs={(t) => ({ "data-testid": `mini-badge-${t.id}` })}
    />
  );
}
