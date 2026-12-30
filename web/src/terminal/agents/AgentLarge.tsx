// AGENTLARGE - one agent in the main area of the terminal page, at a glance or with all its turns (`AgentSides.tsx`),
// at a reading width over the terminal or the Conversation view of its pane. What is under it stays as it is: the terminal is connected, keeps its size and its
// scroll place, and is `inert` meanwhile. The address opens and closes it (`agentLarge.ts`); the list beside it goes on
// and its rows switch it.
//
// It is for reading only: there is no message field and no stop button, because nobody can write to an agent.

import { useContext, useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import type { ConvListHandle } from "../convview/ConvViewList";
import { readerMove } from "../convview/readerKeys";
import { askFocus } from "../focusIntent";
import { useTermRail } from "../rail/context";
import { AgentLargeContext, useLargeAgent, type AgentLargeValue, type AgentRef } from "./agentLarge";
import { StateGlyph } from "./AgentsList";
import { AgentSides, type AgentSide } from "./AgentSides";
import { useAgentsWhere } from "./useAgentsWhere";
import { useOneAgent, type OneAgent } from "./useOneAgent";
import "./agents.css";

export const AGENT_GONE = "This agent is not in the list of this terminal any more.";
export const AGENTS_UNREADABLE = "The agents of this terminal cannot be read now.";
export const AGENT_LOADING = "Loading the agent";

/** One line for an agent that is not in the list, or not yet; null for one that is. */
export function foundText(o: OneAgent): string | null {
  if (o.found === "listed") return null;
  if (o.found === "gone") return AGENT_GONE;
  if (o.found === "unreadable") return AGENTS_UNREADABLE;
  return o.row === null ? AGENT_LOADING : null;
}

/** One press of an arrow key, in px. */
const LINE_PX = 40;

type Scroller = Pick<ConvListHandle, "move" | "scrollByPx">;

/** The glance is a plain box that scrolls: the same keys move it as move the list of the turns. */
function glanceScroller(el: HTMLElement | null): Scroller | null {
  if (el === null) return null;
  const by = (dy: number): void => {
    el.scrollTop += dy;
  };
  return {
    scrollByPx: by,
    move: (to) => {
      if (to === "start") el.scrollTop = 0;
      else if (to === "end") el.scrollTop = el.scrollHeight;
      else by((to === "pageUp" ? -0.9 : 0.9) * el.clientHeight);
    },
  };
}

/**
 * The reading keys, also while what they scroll does not have the keyboard. In the list the browser
 * does it, but for the terminal's own scroll chords (Shift), which move the turns everywhere in the view.
 */
function scrollKey(e: KeyboardEvent<HTMLElement>, list: Scroller | null): boolean {
  const { key, shiftKey, ctrlKey, altKey, metaKey } = e;
  if (list === null || ctrlKey || altKey || metaKey) return false;
  const inList = (e.target as Element).closest(".kb-convview__scroll") !== null;
  if (inList && !shiftKey) return false;
  // Space on a button presses it.
  const space = key === " " && e.target === e.currentTarget;
  const to = space ? (shiftKey ? "pageUp" : "pageDown") : readerMove({ key, shiftKey: true, ctrlKey, altKey, metaKey });
  if (to !== null) list.move(to);
  else if (!shiftKey && (key === "ArrowUp" || key === "ArrowDown")) list.scrollByPx(key === "ArrowUp" ? -LINE_PX : LINE_PX);
  else return false;
  return true;
}

/** Everything beside `el` that stands before it is out of reach. What comes there later too: the reader opens by itself. */
function coverBeside(el: HTMLElement): () => void {
  const held = new Set<Element>();
  const hold = (): void => {
    for (let at = el.previousElementSibling; at !== null; at = at.previousElementSibling) {
      if (at.hasAttribute("inert")) continue;
      at.setAttribute("inert", "");
      held.add(at);
    }
  };
  hold();
  const added = new MutationObserver(hold);
  if (el.parentElement !== null) added.observe(el.parentElement, { childList: true });
  return () => {
    added.disconnect();
    for (const at of held) at.removeAttribute("inert");
  };
}

/** The large view of terminal `termId`, or nothing. It lies over what stands before it in the pane. */
export function AgentLarge({ termId }: { termId: string }): ReactElement | null {
  const large = useContext(AgentLargeContext);
  const open = useLargeAgent(termId);
  const { sid, presumed, harness } = useTermRail();
  if (large === null || open === null) return null;
  // The daemon answers for a verified session only.
  const verified = presumed === true ? undefined : sid || undefined;
  return <View key={verified ?? ""} a={open} sid={verified} harness={harness} large={large} />;
}

function View({ a, sid, harness, large }: { a: AgentRef; sid: string | undefined; harness: string; large: AgentLargeValue }): ReactElement {
  const one = useOneAgent(a, sid);
  const { row, group } = one;
  const root = useRef<HTMLDivElement>(null);
  const list = useRef<ConvListHandle | null>(null);
  const glance = useRef<HTMLDivElement | null>(null);
  const [side, setSide] = useState<AgentSide>("glance");
  const where = useAgentsWhere(a.termId, sid, harness, false, row !== null);
  const { termId } = a;
  const { opener } = large;

  // Over the pane, with the keyboard; both are given back at the end.
  useLayoutEffect(() => {
    const el = root.current;
    if (el === null) return;
    const uncover = coverBeside(el);
    const pane = el.closest("[data-kb-pane]");
    const at = document.activeElement;
    // Somebody who types in the other terminal goes on there.
    if (at === null || at === document.body || at === opener.current || el.parentElement?.contains(at) === true) el.focus({ preventScroll: true });
    // The keyboard comes to this pane (Shift+F6): its frame has it in place of a terminal that is covered.
    const onFrame = (e: FocusEvent): void => {
      if (pane === null || e.target !== pane) return;
      window.setTimeout(() => {
        if (document.activeElement === pane) root.current?.focus({ preventScroll: true });
      }, 0);
    };
    document.addEventListener("focusin", onFrame);
    return () => {
      document.removeEventListener("focusin", onFrame);
      const now = document.activeElement;
      const had = now === null || now === document.body || el.contains(now);
      uncover();
      if (!had) return;
      const from = opener.current;
      if (from !== null && from.isConnected) from.focus({ preventScroll: true });
      if (from === null || document.activeElement !== from) askFocus(termId, { from: document.activeElement, touch: false });
    };
  }, [termId, opener]);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>): void => {
    if (e.defaultPrevented) return;
    if (scrollKey(e, side === "glance" ? glanceScroller(glance.current) : list.current)) return e.preventDefault();
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    if (!e.repeat) large.close();
  };
  const at = row === null ? -1 : group.findIndex((r) => r.key === row.key);
  const step = (dir: 1 | -1): void => {
    const to = at === -1 ? undefined : group[at + dir];
    if (to !== undefined) large.show({ termId, run: to.run, agent: to.agent.id }, null);
  };
  const says = foundText(one);
  const name = row?.agent.label ?? "Agent";
  return (
    <div
      ref={root}
      className="kb-agents kb-agentlarge"
      role="region"
      aria-label={`Agent ${name}`}
      data-testid="agent-large"
      data-kb-wheel-own=""
      data-agent={row?.agent.id}
      data-state={row?.agent.state}
      tabIndex={-1}
      onKeyDown={onKeyDown}
    >
      <div className="kb-agentlarge__head">
        <div className="kb-agentlarge__line">
          {row !== null ? (
            <span className="kb-agents__mark">
              <StateGlyph state={row.agent.state} />
            </span>
          ) : null}
          <h2 className="kb-agentlarge__name" title={name} data-testid="agent-large-name">
            {name}
          </h2>
          <span className="kb-agentlarge__acts">
            {at !== -1 && group.length > 1 ? (
              <>
                <span className="kb-agents__dim" data-testid="agent-large-place">{`${at + 1} of ${group.length}`}</span>
                {/* Not `disabled`: at the end of the list the button would lose the keyboard. */}
                <IconBtn
                  className="kb-agentlarge__btn"
                  label="Previous agent"
                  testId="agent-large-prev"
                  icon={<Icon.ArrowUp aria-hidden="true" />}
                  aria-disabled={at === 0 ? true : undefined}
                  onClick={() => step(-1)}
                />
                <IconBtn
                  className="kb-agentlarge__btn"
                  label="Next agent"
                  testId="agent-large-next"
                  icon={<Icon.ArrowDown aria-hidden="true" />}
                  aria-disabled={at === group.length - 1 ? true : undefined}
                  onClick={() => step(1)}
                />
              </>
            ) : null}
            <IconBtn className="kb-agentlarge__btn" label="Close the agent" keys="Esc" testId="agent-large-close" icon={<Icon.X aria-hidden="true" />} onClick={large.close} />
          </span>
        </div>
      </div>
      {says !== null ? (
        <p className="kb-agents__note kb-agentlarge__says" role="status" data-testid="agent-large-says">
          {says}{" "}
          {one.found === "loading" ? null : (
            <button type="button" className="kb-agentlarge__close" data-testid="agent-large-says-close" onClick={large.close}>
              Close
            </button>
          )}
        </p>
      ) : null}
      {row !== null && where !== null ? (
        <AgentSides
          where={where}
          row={row}
          one={one}
          side={side}
          onSide={setSide}
          large
          listRef={list}
          glanceRef={glance}
          onAgent={(id) => large.show({ termId, run: row.run, agent: id }, null)}
          // The prompt is under this view.
          onQuoted={large.close}
        />
      ) : null}
    </div>
  );
}
