// PHUI-TERM - the phone More sheet's action registry.
//
// The verbs that moved into More live in four different components: Fit and Release in the dock (they own the
// take/release calls), Commands in the key bar (it owns the sheet), the replies editor in the quick replies
// (they own the list). More is rendered by the panel, so each owner REGISTERS a handler here and More only
// calls it. One tiny external store, phone-local: no server, no persistence, nothing survives the panel.
// Font size and full screen are owned by the panel itself and reach More as props, not through this store.

import { createContext, useContext, useEffect, useRef, useSyncExternalStore } from "react";

/** What the dock offers: Fit always, Release only while the web owns the grid (and the owner is known). */
export interface GridActions {
  fit: () => void;
  /** Absent when Release is not offered. */
  release: (() => void) | null;
  /** A take or release is in flight: both rows are disabled. */
  busy: boolean;
}

export interface MoreActionsState {
  grid?: GridActions;
  /** Open the Commands sheet (the key bar owns it). */
  commands?: () => void;
  /** Open the quick-replies editor (the replies own it). */
  replies?: () => void;
}

export type MoreActionKey = keyof MoreActionsState;

export interface MoreActionsStore {
  get(): MoreActionsState;
  subscribe(cb: () => void): () => void;
  set<K extends MoreActionKey>(key: K, value: MoreActionsState[K] | undefined): void;
}

const EMPTY: MoreActionsState = {};

export function createMoreActions(): MoreActionsStore {
  let state: MoreActionsState = EMPTY;
  const subs = new Set<() => void>();
  return {
    get: () => state,
    subscribe(cb) {
      subs.add(cb);
      return () => {
        subs.delete(cb);
      };
    },
    set(key, value) {
      if (state[key] === value) return;
      const next: MoreActionsState = { ...state };
      if (value === undefined) delete next[key];
      else (next as Record<string, unknown>)[key] = value;
      state = next;
      for (const cb of [...subs]) cb();
    },
  };
}

export const MoreActionsContext = createContext<MoreActionsStore | null>(null);

/** The store of the nearest phone panel (null outside one: the owners then register nothing). */
export function useMoreActionsStore(): MoreActionsStore | null {
  return useContext(MoreActionsContext);
}

/** The current registered actions (a stable empty object while nothing is registered). */
export function useMoreActionsState(store: MoreActionsStore | null): MoreActionsState {
  return useSyncExternalStore(
    store ? store.subscribe : noSubscribe,
    store ? store.get : getEmpty,
    getEmpty,
  );
}

function noSubscribe(): () => void {
  return () => {};
}

function getEmpty(): MoreActionsState {
  return EMPTY;
}

/**
 * Register a handler for the lifetime of the calling component. `fn` may change every render: the registered
 * wrapper always calls the latest one, so a re-render never re-registers (and never re-renders More).
 * `enabled` false registers nothing.
 */
export function useRegisterMoreAction(key: "commands" | "replies", fn: () => void, enabled = true): void {
  const store = useMoreActionsStore();
  const latest = useRef(fn);
  latest.current = fn;
  useEffect(() => {
    if (!store || !enabled) return;
    store.set(key, () => latest.current());
    return () => store.set(key, undefined);
  }, [store, key, enabled]);
}

/** Register the dock's grid verbs. Re-registers only when `release` appears or goes or `busy` flips. */
export function useRegisterGridActions(fit: () => void, release: (() => void) | null, busy: boolean): void {
  const store = useMoreActionsStore();
  const fitRef = useRef(fit);
  fitRef.current = fit;
  const releaseRef = useRef(release);
  releaseRef.current = release;
  const canRelease = release !== null;
  useEffect(() => {
    if (!store) return;
    store.set("grid", {
      fit: () => fitRef.current(),
      release: canRelease ? () => releaseRef.current?.() : null,
      busy,
    });
    return () => store.set("grid", undefined);
  }, [store, canRelease, busy]);
}
