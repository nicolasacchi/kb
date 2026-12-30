// AGENTVIEW - the two sides of an agent that fills the pane or the phone's screen: "At a glance" first, "All turns"
// when it is asked for. Only the side that shows is there, so the turns are read while somebody looks at them and at no
// other time. Which side it is belongs to the view, not to the agent: it stays while the reader goes from one agent to
// the next.

import { lazy, Suspense, type ReactElement, type RefObject } from "react";
import type { ConvListHandle } from "../convview/ConvViewList";
import { AgentGlance } from "./AgentGlance";
import type { AgentsWhere } from "./AgentsList";
import type { AgentRow } from "./agentsModel";
import { CapturedLink } from "./CapturedLink";
import type { OneAgent } from "./useOneAgent";

/** The turns bring the whole turn list with them: loaded when they are asked for first. */
const AgentTurns = lazy(() => import("./AgentTurns"));

export type AgentSide = "glance" | "turns";

export interface AgentSidesProps {
  where: AgentsWhere;
  row: AgentRow;
  one: OneAgent;
  side: AgentSide;
  onSide(side: AgentSide): void;
  /** In the main area of a computer: the turns have all the height and a reading width. */
  large?: boolean;
  listRef?: RefObject<ConvListHandle | null>;
  glanceRef?: RefObject<HTMLDivElement | null>;
  onAgent(id: string): void;
  onQuoted(): void;
}

const SIDES: readonly (readonly [AgentSide, string])[] = [
  ["glance", "At a glance"],
  ["turns", "All turns"],
];

export function AgentSides({ where, row, one, side, onSide, large = false, listRef, glanceRef, onAgent, onQuoted }: AgentSidesProps): ReactElement {
  const { agent } = row;
  return (
    <>
      <div className="kb-agentsides" role="group" aria-label="What to show of the agent">
        {SIDES.map(([id, label]) => (
          <button key={id} type="button" className="kb-agentsides__btn" data-testid={`agent-side-${id}`} aria-pressed={side === id} onClick={() => onSide(id)}>
            {label}
          </button>
        ))}
      </div>
      {side === "glance" ? (
        // A box of its own for each agent: the next one starts at its top.
        <div key={row.key} ref={glanceRef} className="kb-agentsides__glance" data-testid="agent-glance-scroll">
          <AgentGlance
            where={where}
            row={row}
            asOf={one.asOf}
            now={one.now}
            labelOf={one.labelOf}
            nameless
            elsewhere="All turns shows all it said and did."
            onAgent={onAgent}
            onQuoted={onQuoted}
          />
        </div>
      ) : (
        <>
          <CapturedLink agent={agent} cards={where.cards} reader={where.reader ?? null} />
          <Suspense fallback={<p className="kb-agents__note">Loading turns</p>}>
            <AgentTurns
              key={row.key}
              termId={where.termId}
              sid={where.sid}
              run={row.run}
              agent={agent.id}
              name={agent.label}
              state={agent.state}
              phone={where.phone}
              skin={where.skin}
              linkCtx={where.linkCtx}
              harness={where.harness}
              large={large}
              listRef={listRef}
            />
          </Suspense>
        </>
      )}
    </>
  );
}
