// AGENTSUI - what one agent says and does, read while it works. The turns are drawn by the Conversation view's own
// list, as a captured subagent's are (`ConvSubagentTurns`), and for the same reasons every context that makes a row
// act is taken away here: no Run, no "Save to kb", no find, and "in progress" is this agent's own open turn. There is
// no message field and no stop button: nobody can write to an agent.
//
// The list opens at the newest turn and follows while it stands at its end. A long transcript starts at its newest
// turns; what is before them is not asked for.

import { useContext, useMemo, useRef, useState, type CSSProperties, type MouseEvent, type ReactElement, type RefObject } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import type { Turn } from "../../api/generated/Turn";
import type { TermAgentState } from "../../api/generated/TermAgentState";
import { agentTailKey, useAgentTail } from "../../hooks/useTermAgents";
import { TERM_FONT_FAMILY } from "../fonts";
import { ConvIcon, ConvPhoneContext } from "../convview/ConvIcon";
import { ConvRunContext } from "../convview/ConvRun";
import { ConvHighlightContext, keepFocus, NO_HIGHLIGHT } from "../convview/ConvText";
import { ConvFullContext } from "../convview/ConvToolLine";
import { ConvViewList, type ConvListHandle } from "../convview/ConvViewList";
import { groupTurns } from "../convview/convKinds";
import { EMPTY_CTX, type LinkCtx } from "../convview/convLinks";
import { statesFromPrefs } from "../convview/convState";
import { useConvTheme } from "../convview/convTheme";
import { useConvViewPrefs } from "../convview/convViewPrefs";
import { widthCss } from "../convview/convWidth";
import { FromHereContext } from "../ways/context";
import { ConvSaveContext } from "../convview/save/saveContext";
import { ConvQuoteContext } from "../quote/quoteContext";
import { ConvProvisionalContext } from "../convview/tailContext";
import "../convview/convview.css";
import "../convview/convphone.css";
import "./agents.css";

export const AGENT_TURNS_LOADING = "Loading turns";
export const AGENT_TURNS_EMPTY = "No turns yet.";
export const AGENT_TURNS_NOT_FOUND = "This agent's turns were not found.";
export const AGENT_TURNS_FAILED = "Could not load this agent's turns.";
/** The scroller of an agent's list; never the view's own `convview-scroll`, which the view finds by its id. */
export const AGENT_SCROLL_TEST_ID = "agent-turns-scroll";

export interface AgentTurnsProps {
  termId: string;
  sid: string;
  /** The run the agent is listed under; absent for one the session started itself. */
  run: string | undefined;
  agent: string;
  /** Its name, for the region's label. */
  name: string;
  state: TermAgentState;
  phone: boolean;
  /** The turns are drawn outside a Conversation view, so they bring its colours along. */
  skin: boolean;
  linkCtx?: LinkCtx | undefined;
  harness?: string | undefined;
  /** In the main area (`AgentLarge.tsx`): all the height, a reading width, and a button back to the newest turn. */
  large?: boolean;
  /** The list, for a view around it that has the keyboard. */
  listRef?: RefObject<ConvListHandle | null> | undefined;
}

const nowhere = (): void => undefined;

// Every line of an agent's file is marked as another agent's turn, which the turn list hides. Here they are the
// conversation itself. A turn that was cleared once keeps its identity, so a poll draws only what changed.
const cleared = new WeakMap<Turn, Turn>();
function own(t: Turn): Turn {
  if (!t.sidechain) return t;
  let c = cleared.get(t);
  if (c === undefined) {
    c = { ...t, sidechain: false };
    cleared.set(t, c);
  }
  return c;
}

export default function AgentTurns(p: AgentTurnsProps): ReactElement {
  const tail = useAgentTail(p.termId, p.sid, p.run, p.agent, p.state === "open");
  const queries = useContext(QueryClientContext);
  const retry = (e: MouseEvent<HTMLButtonElement>): void => {
    // The button goes away with this: a keyboard that was on it stays in the panel or the view around it.
    if (document.activeElement === e.currentTarget) e.currentTarget.closest<HTMLElement>("[tabindex]")?.focus({ preventScroll: true });
    void queries?.refetchQueries({ queryKey: agentTailKey(p.termId, p.sid, p.run, p.agent), exact: true });
  };
  const stored = useConvViewPrefs();
  const states = useMemo(() => statesFromPrefs(stored.kinds), [stored.kinds]);
  const turns = tail?.turns;
  const grouped = useMemo(() => groupTurns((turns ?? []).map(own)), [turns]);
  // Moves with every answer that changed something: a reader at the end follows it.
  const rev = useRef(0);
  const followRev = useMemo(() => (rev.current += 1), [turns]); // eslint-disable-line react-hooks/exhaustive-deps
  const open = p.state === "open" ? (turns?.find((t) => t.provisional)?.id ?? null) : null;

  const ownList = useRef<ConvListHandle | null>(null);
  const list = p.listRef ?? ownList;
  const [atEnd, setAtEnd] = useState(true);
  const toLatest = (): void => {
    list.current?.scrollToEnd();
    // The button goes away with this.
    list.current?.focus();
  };

  const root = useRef<HTMLDivElement | null>(null);
  const theme = useConvTheme(root);
  const style = useMemo<CSSProperties>(
    () => ({
      fontFamily: TERM_FONT_FAMILY,
      ...(p.skin ? theme : {}),
      ...(p.skin && stored.font !== null ? ({ "--kbcv-font-size": `${stored.font}px` } as CSSProperties) : {}),
      ...(p.large ? ({ "--kbcv-col": widthCss(stored.width) } as CSSProperties) : {}),
    }),
    [p.skin, p.large, theme, stored.font, stored.width],
  );

  let body: ReactElement;
  if (tail === undefined) body = <p className="kb-agents__note">{AGENT_TURNS_LOADING}</p>;
  else if (!tail.available) {
    body =
      tail.reason === "not-found" ? (
        <p className="kb-agents__note">{AGENT_TURNS_NOT_FOUND}</p>
      ) : (
        <p className="kb-agents__note">
          {AGENT_TURNS_FAILED}{" "}
          <button type="button" className="kb-agents__retry" data-testid="agent-turns-retry" onMouseDown={keepFocus} onClick={retry}>
            Retry
          </button>
        </p>
      );
  } else if (grouped.blocks.length === 0) body = <p className="kb-agents__note">{AGENT_TURNS_EMPTY}</p>;
  else {
    body = (
      <ConvViewList
        ref={list}
        blocks={grouped.blocks}
        hiddenSubagent={grouped.hiddenSubagentTurns}
        visibleCount={grouped.visibleTurns}
        total={grouped.visibleTurns}
        canLoadOlder={false}
        loadingOlder={false}
        onLoadOlder={nowhere}
        states={states}
        linkCtx={p.linkCtx ?? EMPTY_CTX}
        presumed={false}
        place={null}
        onPlace={nowhere}
        onAtEnd={p.large === true ? setAtEnd : nowhere}
        foldWork={stored.foldWork}
        followKey={String(followRev)}
        scrollTestId={AGENT_SCROLL_TEST_ID}
        {...(p.harness !== undefined ? { harness: p.harness } : {})}
      />
    );
  }

  return (
    <div
      ref={root}
      className={`${p.skin ? "kb-convview kb-agents__turns kb-agents__turns--skin" : "kb-agents__turns"}${p.large === true ? " kb-agents__turns--large" : ""}`}
      {...(p.phone ? { "data-phone": "" } : {})}
      data-testid="agent-turns"
      data-state={p.state}
      role="group"
      aria-label={`Turns of ${p.name}`}
      style={style}
    >
      <ConvPhoneContext.Provider value={p.phone}>
        <ConvRunContext.Provider value={null}>
          <FromHereContext.Provider value={null}>
          <ConvSaveContext.Provider value={null}>
          <ConvQuoteContext.Provider value={null}>
            <ConvProvisionalContext.Provider value={open}>
              <ConvHighlightContext.Provider value={NO_HIGHLIGHT}>
                <ConvFullContext.Provider value={null}>{body}</ConvFullContext.Provider>
              </ConvHighlightContext.Provider>
            </ConvProvisionalContext.Provider>
          </ConvQuoteContext.Provider>
          </ConvSaveContext.Provider>
          </FromHereContext.Provider>
        </ConvRunContext.Provider>
      </ConvPhoneContext.Provider>
      {p.large === true && !atEnd ? (
        <button type="button" className="kb-convview__latest kb-agents__latest" data-testid="agent-latest" title="Go to the newest turn" onClick={toLatest}>
          <ConvIcon name="latest" phone={false} />
          Latest
        </button>
      ) : null}
    </div>
  );
}
