import { useCallback, useEffect, useRef } from "react";
import { useCloseRequest, type CloseRequestOptions } from "@kb/ui/useCloseRequest";

// Back for the phone terminal sheet where the platform has no CloseWatcher
// (Safari, iOS): while the sheet is open the hook owns ONE history entry, so
// the edge swipe pops that entry and closes the sheet instead of leaving the
// page. Terminal-only: `useCloseRequest` stays a strict no-op without the API
// and the reader's one-entry-per-artifact history is untouched.
//
// - With a CloseWatcher the hook does nothing (Android Back already works).
// - Inactive: nothing is pushed, Back behaves as before.
// - Closed by the sheet's own button: the entry is popped again with
//   `history.back()`, so closing never leaves a stray entry behind.
// - The existing `history.state` is kept (the router stores its index there).
// - StrictMode's effect replay reuses the entry instead of pushing a second.
// - An entry whose owner is gone (a switch to another terminal remounts the hook
//   while the old sheet's entry is still on top; a reload keeps the state) is
//   ADOPTED, never stacked: one Back always closes the sheet once. The previous
//   owner's deferred pop checks the registry and stands down.
//
// What opens OVER the sheet (the conversation, More, Commands, Find, the panels,
// the Terminals list) owns no entry. It is a layer in one stack, in the order the
// layers opened. A Back that takes the sheet's entry away while a layer is open puts
// the same entry back and closes the top layer; with no layer it closes the sheet.
// `useTermLayer` is for a layer; an instance of `useSheetHistory` that starts while
// another one is alive is a layer too.
//
// Review changes and an agent's page are entries of the address, above the sheet's:
// a Back that leaves one of them closes nothing here.

const KEY = "kbSheet";

/** Where an entry stands: the router's index and key. The sheet's entry carries those of the entry under it. */
interface Place {
  idx: unknown;
  key: unknown;
}

/** The hook instance an entry belongs to. */
interface Owner {
  place: Place;
  /** Mounted and active. Off at once in the cleanup; the pop itself is deferred. */
  alive: boolean;
  /** A pop is in flight (back() is async): a second Close before the popstate must not leave the page. */
  popping: boolean;
  /** Its entry is given up for a move to another page (`offSheetEntry`): the pop closes nothing. */
  released: boolean;
}

// entry id -> the hook instance that currently owns it. A release (cleanup) pops
// the entry only while its instance is still the owner; an adopting instance
// takes over before the deferred pop runs.
const owners = new Map<string, Owner>();

interface Layer {
  close: () => void;
}

/** The open layers, the top one last. */
const layers: Layer[] = [];

/** Puts a layer on top of the stack. Returns what takes it off again (safe to call twice). */
function registerLayer(close: () => void): () => void {
  const layer: Layer = { close };
  layers.push(layer);
  return () => {
    const i = layers.indexOf(layer);
    if (i !== -1) layers.splice(i, 1);
  };
}

const entryState = (): Record<string, unknown> => (window.history.state ?? {}) as Record<string, unknown>;

const keyOf = (state: Record<string, unknown>): string | undefined => {
  const v = state[KEY];
  return typeof v === "string" && v !== "" ? v : undefined;
};
const currentKey = (): string | undefined => keyOf(entryState());

const placeOf = ({ idx, key }: Record<string, unknown>): Place => ({ idx, key });

/**
 * Whether the entry with this state (the current one unless given) is the sheet's. The router may have written over
 * it (it clears what an entry's state says once), and then it has the same index and a key of its own.
 */
function onEntry(id: string, own: Place, state = entryState()): boolean {
  const at = placeOf(state);
  return keyOf(state) === id || (at.idx === own.idx && at.key !== own.key);
}

function hasCloseWatcher(): boolean {
  return typeof window !== "undefined" && typeof (window as unknown as { CloseWatcher?: unknown }).CloseWatcher === "function";
}

// Returns `popOwnEntry()`: the sheet's close button calls it FIRST. When the hook
// owns an entry it pops it with `history.back()` (the popstate closes the sheet
// through `onClose`, which for the sessions page is a `replace` of `?term=` on
// the entry below) and returns true; else false and the caller closes directly.
// Closing by replacing the URL on top of our entry would strand it and make
// Back re-open the sheet from the `?term=` entry underneath.
// A layer has no entry: it leaves the stack and returns false, and history does not move.
export function useSheetHistory(active: boolean, onClose: () => void): () => boolean {
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const entryRef = useRef<string | null>(null);
  const layerOff = useRef<(() => void) | null>(null);
  const ownerRef = useRef<Owner>({ place: { idx: undefined, key: undefined }, alive: false, popping: false, released: false });

  const popOwnEntry = useCallback((): boolean => {
    if (layerOff.current !== null) {
      layerOff.current();
      layerOff.current = null;
      return false;
    }
    if (entryRef.current === null) return false;
    const owner = ownerRef.current;
    if (owner.popping || owner.released) return true;
    if (!onEntry(entryRef.current, owner.place)) return false;
    owner.popping = true;
    window.history.back();
    return true;
  }, []);

  useEffect(() => {
    if (!active || typeof window === "undefined" || hasCloseWatcher()) return;
    const owner = ownerRef.current;
    if (entryRef.current === null && [...owners.values()].some((o) => o !== owner && o.alive)) {
      // Opened over a sheet that has the entry.
      const off = registerLayer(() => onCloseRef.current());
      layerOff.current = off;
      return () => {
        off();
        layerOff.current = null;
      };
    }
    owner.alive = true;
    if (entryRef.current === null) {
      let id = currentKey();
      // With an id, the entry on top is a sheet entry nobody owns any more: it is taken over.
      if (id === undefined) {
        id = `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 8)}`;
        window.history.pushState({ ...entryState(), [KEY]: id }, "");
      }
      entryRef.current = id;
      owner.place = placeOf(entryState());
      owner.released = false;
      owners.set(id, owner);
    }
    const onPop = (e: PopStateEvent): void => {
      const id = entryRef.current;
      // The entry went already, with its close or for a move to another page. A step after that is not the sheet's,
      // also when it is heard before the sheet has left the page.
      if (id === null) return;
      // The state Back arrived at, not the one there now. The router hears of the Back first, and React draws the page
      // before this listener runs: a page that clears its entry's state then has given the entry below a new key, and
      // it would pass for the sheet's own.
      const arrived = (e.state ?? {}) as Record<string, unknown>;
      if (onEntry(id, owner.place, arrived)) return;
      if (!owner.released) {
        const at = placeOf(arrived);
        const own = owner.place;
        // Still above our entry: from one page over the sheet back to another.
        if (typeof at.idx === "number" && typeof own.idx === "number" && at.idx > own.idx) return;
        const top = layers[layers.length - 1];
        if (top !== undefined && !owner.popping && at.idx === own.idx) {
          owner.place = placeOf(entryState());
          window.history.pushState({ ...entryState(), [KEY]: id }, "");
          top.close();
          return;
        }
      }
      // Our entry is gone (Back): the sheet closes, nothing more to pop.
      owners.delete(id);
      entryRef.current = null;
      owner.alive = false;
      owner.popping = false;
      if (owner.released) {
        owner.released = false;
        return;
      }
      onCloseRef.current();
    };
    window.addEventListener("popstate", onPop);
    return () => {
      window.removeEventListener("popstate", onPop);
      owner.alive = false;
      owner.popping = false;
      const id = entryRef.current;
      if (id === null) return;
      // Deferred one microtask so a StrictMode replay (same task) keeps the entry.
      queueMicrotask(() => {
        if (owner.alive || entryRef.current !== id) return;
        entryRef.current = null;
        // Another hook instance adopted this entry meanwhile: it is theirs to pop.
        if (owners.get(id) !== owner) return;
        owners.delete(id);
        // Only pop an entry that is still ours (a route change moved on), and not one on its way out.
        if (currentKey() === id && !owner.released) window.history.back();
      });
    };
  }, [active]);
  return popOwnEntry;
}

/**
 * Something that opened over the terminal and that Back closes first: `useCloseRequest` where the browser has
 * CloseWatcher, a layer over the sheet's entry where it has not. Never both, so one Back closes one layer.
 */
export function useTermLayer(active: boolean, close: () => void, opts?: CloseRequestOptions): void {
  useCloseRequest(active, close, opts);
  const closeRef = useRef(close);
  closeRef.current = close;
  useEffect(() => {
    if (!active || hasCloseWatcher()) return;
    return registerLayer(() => closeRef.current());
  }, [active]);
}

/**
 * Run `go`, which leaves the terminal's page for another one, from the page's own entry. While the sheet's entry is
 * on top it is popped first, and the sheet is not closed by that. A page opened on top of it would leave it in
 * between, where the way back to the hub, which counts the pages (`hubDepth`), falls one short.
 */
export function offSheetEntry(go: () => void): void {
  const found = [...owners].find(([id, o]) => o.alive && onEntry(id, o.place));
  if (found === undefined) return go();
  const owner = found[1];
  // Already on the way, to another page or closed: the first one counts.
  if (owner.released || owner.popping) return;
  owner.released = true;
  window.addEventListener("popstate", () => go(), { once: true });
  window.history.back();
}
