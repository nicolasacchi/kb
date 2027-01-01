// The terminals this browser tab keeps open while the reader looks at something else.
//
// A panel (`TerminalPanel.tsx`) comes and goes with its page; the engine under it (`engine.ts`: the
// xterm Terminal, its connection, its pictures) stays here, so coming back shows the same screen at
// the same place. An engine is SHOWN by one panel, or PARKED (connection open, output parsed, nothing
// drawn), or ASLEEP (connection closed, screen kept, resumes when shown), until it is disposed.
//
// This module decides which engines stay and for how long. It never touches a terminal byte and
// imports nothing from `@xterm/*`, nor anything that does: the hub's lists call it from the entry
// chunk (`no-static-xterm.test.ts`). Nothing here is written to browser storage.
//
// The page's own signals are bound once, here, for every engine: only the shown ones reconnect when
// the network or the tab comes back, so a returning tab costs one ticket for each terminal on screen
// (one, or two side by side), not one per terminal it holds.

import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { onBackAgain } from "./backAgain";
import { bindNetworkKicks } from "./networkKicks";
import { opensAsConversation } from "./openAs";
import { premintTicket } from "./ticketStash";

export type EngineKind = "desktop" | "phone";

/** What the pool needs of an engine. The panel chunk supplies the real one. */
export interface PooledEngine {
  readonly termId: string;
  /** Fixed at creation: a phone engine is never given to a desktop panel, nor the reverse. */
  readonly kind: EngineKind;
  /**
   * The stream was live at least once and may go on. An engine that never was, or one the server
   * refused, is disposed instead of parked: opening it again has to start over.
   */
  everLive(): boolean;
  /** The program ended, or the terminal is gone. */
  ended(): boolean;
  /** Estimated buffer bytes: rows held x columns x 12. */
  bytes(): number;
  /** Not on screen, socket open or closed. Refuses input and page effects. */
  setParked(parked: boolean): void;
  /**
   * Parked, and about to be shown: a tap that stopped sending goes on now. False: it was not shown,
   * so the tap stops again. Everything else of a parked engine stays, and nothing happens without such a tap.
   */
  setComing(coming: boolean): void;
  /** The browser tab hid or showed (a shown engine releases its socket after three minutes hidden). */
  setHidden(hidden: boolean): void;
  /** The open socket carries nothing while parked: the tap stopped sending. It may stay open. */
  quietSocket(): boolean;
  /** Release the socket now and keep the position. */
  sleep(): void;
  /** Resume now (one mint, one socket) if asleep; otherwise probe as `kick()` does. */
  wake(): void;
  /** The daemon answers again: try now if a try is waiting. May come often. */
  nudge(): void;
  setTheme(): void;
  dispose(): void;
}

export interface OpenTerminal {
  id: string;
  shown: boolean;
  asleep: boolean;
}

export const POOL_LIMITS = {
  desktop: { kept: 6, openSockets: 3, sleepAfterMs: 60_000, dropAfterMs: 30 * 60_000, bytes: 256 * 1024 * 1024 },
  phone: { kept: 3, openSockets: 1, sleepAfterMs: 20_000, dropAfterMs: 10 * 60_000, bytes: 64 * 1024 * 1024 },
} as const;

/** A press that has not led to its terminal by now does not: the tap is told to be silent again. */
export const COMING_MS = 3000;

interface Entry {
  readonly termId: string;
  readonly engine: PooledEngine;
  /** Names the panel that shows it: a cleanup that carries an older token changes nothing. */
  token: number;
  shown: boolean;
  asleep: boolean;
  /** When it was last on screen, and when its socket was last wanted (counter values, not clocks). */
  shownAt: number;
  usedAt: number;
  timer: ReturnType<typeof setTimeout> | null;
  /** Runs from a press until the terminal is shown, COMING_MS at most. */
  comingTimer: ReturnType<typeof setTimeout> | null;
}

/** The kept engines. Insertion order is the opening order, and never changes while one is held. */
const pool = new Map<string, Entry>();
/** Engines of a second panel for a terminal that is on screen already: never listed, never kept. */
const privates = new Set<Entry>();
/** The one `prepareTerminal` woke last, until a terminal is shown: it is about to be on screen. */
let coming: Entry | null = null;
let stamp = 0;
let unbindPage: (() => void) | null = null;

let snapshot: readonly OpenTerminal[] = [];
const listeners = new Set<() => void>();

function changed(): void {
  const next = [...pool.values()].map((e): OpenTerminal => ({ id: e.termId, shown: e.shown, asleep: e.asleep }));
  const same =
    next.length === snapshot.length &&
    next.every((t, i) => t.id === snapshot[i].id && t.shown === snapshot[i].shown && t.asleep === snapshot[i].asleep);
  if (same) return;
  snapshot = next;
  for (const fn of [...listeners]) fn();
}

const pageHidden = (): boolean => document.visibilityState === "hidden";
const everyEntry = (): Entry[] => [...pool.values(), ...privates];

function bindPage(): void {
  if (unbindPage !== null) return;
  const wakeShown = (): void => {
    for (const e of everyEntry()) if (e.shown) e.engine.wake();
  };
  const onHidden = (hidden: boolean): void => {
    for (const e of everyEntry()) {
      e.engine.setHidden(hidden);
      if (hidden && !e.shown) putToSleep(e);
    }
    changed();
  };
  const onTheme = (): void => {
    for (const e of everyEntry()) e.engine.setTheme();
  };
  const unbindKicks = bindNetworkKicks(window, document, wakeShown, onHidden);
  const unbindBack = onBackAgain(() => {
    if (pageHidden()) return;
    for (const e of everyEntry()) if (e.shown) e.engine.nudge();
  });
  window.addEventListener(THEME_APPLIED_EVENT, onTheme);
  unbindPage = () => {
    unbindKicks();
    unbindBack();
    window.removeEventListener(THEME_APPLIED_EVENT, onTheme);
  };
}

function arm(e: Entry, ms: number, fn: () => void): void {
  disarm(e);
  e.timer = setTimeout(() => {
    e.timer = null;
    fn();
    changed();
  }, ms);
}

function disarm(e: Entry): void {
  if (e.timer !== null) clearTimeout(e.timer);
  e.timer = null;
}

/** Its output may come from now on; unless it is shown soon, it stops again and the socket costs nothing as before. */
function startComing(e: Entry): void {
  stopComing(e);
  e.engine.setComing(true);
  e.comingTimer = setTimeout(() => {
    e.comingTimer = null;
    e.engine.setComing(false);
  }, COMING_MS);
}

function stopComing(e: Entry): void {
  if (e.comingTimer !== null) clearTimeout(e.comingTimer);
  e.comingTimer = null;
}

/** Parked with its socket open: it sleeps after a while, or, when the socket costs nothing, stays until it is dropped. */
function armParked(e: Entry): void {
  const { sleepAfterMs, dropAfterMs } = POOL_LIMITS[e.engine.kind];
  arm(e, sleepAfterMs, () => {
    if (e.engine.quietSocket()) arm(e, dropAfterMs - sleepAfterMs, () => drop(e));
    else putToSleep(e);
  });
}

function markAsleep(e: Entry): void {
  e.asleep = true;
  arm(e, POOL_LIMITS[e.engine.kind].dropAfterMs, () => drop(e));
}

function putToSleep(e: Entry): void {
  if (e.asleep) return;
  markAsleep(e);
  e.engine.sleep();
}

function drop(e: Entry): void {
  disarm(e);
  stopComing(e);
  if (coming === e) coming = null;
  privates.delete(e);
  if (pool.get(e.termId) === e) pool.delete(e.termId);
  e.engine.dispose();
  if (pool.size === 0 && privates.size === 0) {
    unbindPage?.();
    unbindPage = null;
  }
}

/** The next one to go: an ended one first, then the one not looked at for longest. Never a shown one. */
function victim(): Entry | null {
  let worst: Entry | null = null;
  for (const e of pool.values()) {
    if (e.shown) continue;
    if (worst === null) worst = e;
    else if (e.engine.ended() !== worst.engine.ended()) worst = e.engine.ended() ? e : worst;
    else if (e.shownAt < worst.shownAt) worst = e;
  }
  return worst;
}

/** Bring the pool back inside its limits. `spare` keeps its socket and is not counted as parked. */
function trim(kind: EngineKind, spare: Entry | null = null): void {
  const max = POOL_LIMITS[kind];
  const over = (): boolean => {
    if (pool.size > max.kept) return true;
    let bytes = 0;
    for (const e of pool.values()) bytes += e.engine.bytes();
    return bytes > max.bytes;
  };
  while (over()) {
    const e = victim();
    if (e === null) break;
    drop(e);
  }
  const open = [...pool.values()]
    .filter((e) => !e.shown && !e.asleep && e !== spare)
    .sort((a, b) => b.usedAt - a.usedAt);
  for (const e of open.slice(max.openSockets)) putToSleep(e);
}

const reusable = (e: Entry, kind: EngineKind): boolean => !e.shown && e.engine.kind === kind && e.engine.everLive();

/** The kept engine `acquireEngine` would hand out, without taking it: for a first render. */
export function peekEngine<E extends PooledEngine>(termId: string, kind: EngineKind): E | null {
  const held = pool.get(termId);
  return held !== undefined && reusable(held, kind) ? (held.engine as E) : null;
}

/**
 * Take the kept engine for this terminal, or make one. The caller owns it until `release` with the
 * same token. `listed` is false for the private engine of a second panel on a terminal that is on
 * screen already.
 */
export function acquireEngine<E extends PooledEngine>(
  termId: string,
  kind: EngineKind,
  make: () => E,
): { engine: E; token: number; reused: boolean; listed: boolean } {
  const held = pool.get(termId);
  const token = ++stamp;
  coming = null;
  if (held !== undefined && reusable(held, kind)) {
    disarm(held);
    stopComing(held);
    held.token = token;
    held.shown = true;
    held.asleep = false;
    held.shownAt = token;
    // One that was pressed but not opened counts as parked again.
    trim(kind);
    changed();
    return { engine: held.engine as E, token, reused: true, listed: true };
  }
  const engine = make();
  const entry: Entry = {
    termId,
    engine,
    token,
    shown: true,
    asleep: false,
    shownAt: token,
    usedAt: token,
    timer: null,
    comingTimer: null,
  };
  const listed = held?.shown !== true;
  bindPage();
  if (listed) {
    // Set over the old entry, not after a delete: the terminal keeps its place in the opening order.
    pool.set(termId, entry);
    if (held !== undefined) drop(held);
    trim(kind);
    changed();
  } else privates.add(entry);
  return { engine, token, reused: false, listed };
}

/** The panel left the screen. Parks the engine (or disposes one that never went live). A stale token does nothing. */
export function releaseEngine(termId: string, token: number): void {
  for (const e of privates) {
    if (e.token !== token) continue;
    drop(e);
    return;
  }
  const e = pool.get(termId);
  if (e === undefined || e.token !== token || !e.shown) return;
  if (!e.engine.everLive()) {
    drop(e);
    changed();
    return;
  }
  e.shown = false;
  e.shownAt = e.usedAt = ++stamp;
  // May report the engine asleep at once (`noteAsleep`): its connection was down.
  e.engine.setParked(true);
  if (pageHidden() || e.engine.ended()) putToSleep(e);
  else if (!e.asleep) armParked(e);
  // The old terminal leaves before the new one is shown: the new one must not cost a third one its socket.
  trim(e.engine.kind, coming);
  changed();
}

/** A parked engine lost its connection and stays without one until it is shown. */
export function noteAsleep(engine: PooledEngine): void {
  const e = pool.get(engine.termId);
  if (e === undefined || e.engine !== engine || e.shown || e.asleep) return;
  markAsleep(e);
  changed();
}

/** Close: disconnect and forget. Safe for an unknown id. */
export function closeOpenTerminal(termId: string): void {
  const e = pool.get(termId);
  if (e === undefined) return;
  drop(e);
  changed();
}

/** Everything goes: access lost, or a test's teardown. */
export function clearPool(): void {
  for (const e of everyEntry()) drop(e);
  changed();
}

/**
 * The reader is about to open this terminal (press, Enter, a key): wake a sleeping engine, let a silent one
 * go on, else pre-mint a ticket. Nothing for one that opens as its conversation: it is not connected before the reader asks for it.
 *
 * `mayScroll`: the press may be the start of a scroll. A sleeping engine then sleeps on, with its ticket asked for:
 * connecting it would cost the terminal looked at last its own connection, where there is room for one.
 */
export function prepareTerminal(termId: string, mayScroll = false): void {
  if (opensAsConversation(termId)) return;
  const e = pool.get(termId);
  if (e === undefined || !e.engine.everLive()) {
    premintTicket(termId);
    return;
  }
  if (e.shown || e.engine.ended()) return;
  if (mayScroll && e.asleep) {
    premintTicket(termId);
    return;
  }
  // Its socket is wanted now, and it is timed as if just parked: a press may not lead to a switch.
  e.asleep = false;
  e.usedAt = ++stamp;
  coming = e;
  armParked(e);
  startComing(e);
  e.engine.wake();
  trim(e.engine.kind);
  changed();
}

/** Ids whose rows left the list: their engines go, except the shown ones. */
export function forgetMissing(present: ReadonlySet<string>): void {
  for (const e of [...pool.values()]) if (!e.shown && !present.has(e.termId)) drop(e);
  changed();
}

/** The held terminal that was on screen most recently, other than `termId`; with `may`, of those it says yes to. */
export function lastShownOther(termId: string, may: (id: string) => boolean = () => true): string | null {
  let last: Entry | null = null;
  for (const e of pool.values()) if (e.termId !== termId && may(e.termId) && (last === null || e.shownAt > last.shownAt)) last = e;
  return last?.termId ?? null;
}

/** For lists: the held terminals, in opening order, the shown ones included. Stable identity until something changes. */
export function openTerminals(): readonly OpenTerminal[] {
  return snapshot;
}

export function subscribeOpenTerminals(fn: () => void): () => void {
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}
