// AGENTLARGE - the agent that is open larger, in the address of the terminal page:
// `/terminals/<id>?agent=<terminal>/<run>/<agent>`. It names its terminal, because there can be two on the page, and
// its run, which is empty for an agent the session started itself. One agent is open at a time.
//
// Opened from the page it is an entry of its own: Back closes it, and another agent takes its place in the same entry.
// On an address that was opened with it, closing takes the word out of the address. The page under it is another entry
// with an address of its own: when the page changes while an agent is open, both change (`move`).

import { createContext, useCallback, useContext, useLayoutEffect, useMemo, useRef } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import type { TermAgent } from "../../api/generated/TermAgent";
import { openTermParam } from "../../lib/termId";
import { dropFocusIntent } from "../focusIntent";
import { fromHubState, hubDepth } from "../hub/termHub";

export const AGENT_PARAM = "agent";

export interface AgentRef {
  termId: string;
  /** The run the agent is listed under; absent for one the session started itself. */
  run: string | undefined;
  agent: string;
}

/** The agent an address opens, or null. */
export function agentOf(search: string): AgentRef | null {
  const m = /^([^/]+)\/([^/]*)\/([^/]+)$/.exec(new URLSearchParams(search).get(AGENT_PARAM) ?? "");
  const termId = openTermParam(m?.[1] ?? null);
  return m === null || termId === null ? null : { termId, run: m[2] === "" ? undefined : m[2], agent: m[3] };
}

/** `search` with no agent open. */
export function withoutAgent(search: string): string {
  const q = new URLSearchParams(search);
  q.delete(AGENT_PARAM);
  const rest = q.toString();
  return rest === "" ? "" : `?${rest}`;
}

/** `search` with this agent open. */
export function withAgent(search: string, a: AgentRef): string {
  const rest = withoutAgent(search);
  return `${rest}${rest === "" ? "?" : "&"}${AGENT_PARAM}=${a.termId}/${encodeURIComponent(a.run ?? "")}/${encodeURIComponent(a.agent)}`;
}

const addAgent = (url: string, a: AgentRef): string => {
  const at = url.indexOf("?");
  return at === -1 ? `${url}${withAgent("", a)}` : `${url.slice(0, at)}${withAgent(url.slice(at), a)}`;
};

/** `url`, another layout of the page at `search`: an agent of a terminal that stays on it stays open. */
export function keepAgent(url: string, search: string, ids: readonly string[]): string {
  const a = agentOf(search);
  return a === null || !ids.includes(a.termId) ? url : addAgent(url, a);
}

/** This row is that agent. One that was tried again is still the same: its old ids are beside the new one. */
export const isAgent = (row: Pick<TermAgent, "id" | "earlier_ids">, run: string | undefined, a: AgentRef): boolean =>
  a.run === run && (row.id === a.agent || row.earlier_ids.includes(a.agent));

const same = (a: AgentRef, b: AgentRef): boolean => a.termId === b.termId && a.run === b.run && a.agent === b.agent;

/** Another address in the place of the page's own. */
export interface PageMove {
  url: string;
  /** The terminals that stay on the page: an agent of one of them stays open. */
  ids: readonly string[];
  /** The router state of the new entry, from that of the one it replaces. */
  state(of: unknown): object | null;
  /** Right before the address changes. */
  start?: () => void;
}

export interface AgentLargeValue {
  open: AgentRef | null;
  /** The address with this agent open, for a link. */
  href(a: AgentRef): string;
  /** Open it. `from` gets the keyboard back when it closes. */
  show(a: AgentRef, from: HTMLElement | null): void;
  close(): void;
  /** Terminal `termId` can show an agent larger now: one that has ended has its card in the place of the view. */
  shows(termId: string): boolean;
  /** Replace the page's address. With an agent over it that is the entry below, so Back finds the page as it is now. */
  move(to: PageMove): void;
  opener: { current: HTMLElement | null };
}

/** Null outside the terminal page: there an agent opens in its list only. */
export const AgentLargeContext = createContext<AgentLargeValue | null>(null);

/** The agent of terminal `termId` that is open larger; null for none. */
export function useLargeAgent(termId: string): AgentRef | null {
  const open = useContext(AgentLargeContext)?.open ?? null;
  return open?.termId === termId ? open : null;
}

/** On an entry that was put over its own page: closing goes back to that. */
interface OverState {
  agentOver?: true;
}

/** The state of an entry put over the one with state `of`. */
const overState = (of: unknown): OverState => {
  const depth = hubDepth(of);
  return { ...(depth > 0 ? fromHubState(depth + 1) : {}), agentOver: true };
};

/** A move under an open agent takes three steps: back to the page's entry, its new address, the agent over it again. */
interface Moving {
  to: PageMove;
  /** Null for an agent whose terminal goes. */
  agent: AgentRef | null;
  next: "replace" | "open" | "done";
  /** The entry the step before was made from. */
  from: string;
}

/** Without a CloseWatcher the phone's sheet owns an entry (`useSheetHistory`). After a reload that lies on top of the agent's. */
const underSheet = (): boolean => typeof (window.history.state as { kbSheet?: unknown } | null)?.kbSheet === "string";

/** The page's side. `ids`: the terminals on it that can show an agent. */
export function useAgentLarge(ids: readonly string[]): AgentLargeValue {
  const location = useLocation();
  const navigate = useNavigate();
  const here = useRef({ location, navigate });
  here.current = { location, navigate };
  const opener = useRef<HTMLElement | null>(null);
  // The entry behind this one is left once, however often it is asked.
  const leaving = useRef(false);
  const moving = useRef<Moving | null>(null);
  useLayoutEffect(() => {
    const m = moving.current;
    const { location: at, navigate: go } = here.current;
    if (m !== null && m.from === at.key) return;
    if (m !== null) m.from = at.key;
    if (m?.next === "replace") {
      m.next = m.agent === null ? "done" : "open";
      m.to.start?.();
      return void go(m.to.url, { replace: true, state: m.to.state(at.state) });
    }
    if (m?.next === "open" && m.agent !== null) {
      m.next = "done";
      return void go(addAgent(m.to.url, m.agent), { state: overState(at.state) });
    }
    moving.current = null;
    leaving.current = false;
  }, [location.key]);

  const show = useCallback((a: AgentRef, from: HTMLElement | null): void => {
    const { location: at, navigate: go } = here.current;
    const now = agentOf(at.search);
    if (moving.current !== null || (now !== null && same(now, a))) return;
    // The view takes the keyboard, not the terminal under it.
    dropFocusIntent();
    const to = { pathname: at.pathname, search: withAgent(at.search, a) };
    if (now !== null) {
      if (opener.current?.isConnected !== true) opener.current = from;
      return void go(to, { replace: true, state: at.state as unknown });
    }
    opener.current = from;
    void go(to, { state: overState(at.state) });
  }, []);
  const close = useCallback((): void => {
    const { location: at, navigate: go } = here.current;
    if (leaving.current || agentOf(at.search) === null) return;
    leaving.current = true;
    const { agentOver, ...rest } = (at.state ?? {}) as OverState;
    if (agentOver === true && !underSheet()) return void go(-1);
    void go({ pathname: at.pathname, search: withoutAgent(at.search) }, { replace: true, state: rest });
  }, []);
  const move = useCallback((to: PageMove): void => {
    const { location: at, navigate: go } = here.current;
    if (leaving.current) return;
    const a = agentOf(at.search);
    if (a !== null && (at.state as OverState | null)?.agentOver === true && !underSheet()) {
      leaving.current = true;
      moving.current = { to, agent: to.ids.includes(a.termId) ? a : null, next: "replace", from: at.key };
      return void go(-1);
    }
    to.start?.();
    void go(keepAgent(to.url, at.search, to.ids), { replace: true, state: to.state(at.state) });
  }, []);

  const { pathname, search } = location;
  const key = ids.join(" ");
  // The view stays as it is while the address under it changes.
  const kept = moving.current?.agent ?? null;
  return useMemo<AgentLargeValue>(() => {
    const a = kept ?? agentOf(search);
    const shows = (termId: string): boolean => key.split(" ").includes(termId);
    return {
      open: a !== null && shows(a.termId) ? a : null,
      href: (x) => `${pathname}${withAgent(search, x)}`,
      show,
      close,
      shows,
      move,
      opener,
    };
  }, [pathname, search, key, kept, show, close, move]);
}
