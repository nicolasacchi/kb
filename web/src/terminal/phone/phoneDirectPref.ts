// PHINPREF - the phone's "type directly in the terminal" pref as a small reactive store.
//
// The persisted value is still the one PHIN0 introduced (`PHONE_DIRECT_KEY` in
// localStorage, "0" = off, absent = on: default on, opt-out), and `?direct=1|0` still seeds it (1 clears an opt-out). What
// this adds is a live value: the Settings checkbox and the dock's switch flip it
// and every mounted `PhoneTerminal` follows without a reload. Browser-local by
// construction (no server state); a missing or throwing storage only costs the
// memory, never an exception.

import { useCallback, useSyncExternalStore } from "react";
import { PHONE_DIRECT_KEY, phoneDirectEnabled } from "./inputProxy";

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

let value: boolean | null = null;
/** Storage did not take the value: the in-memory copy is the only one, so it must outlive the last subscriber. */
let memoryOnly = false;
const subs = new Set<() => void>();
let listening = false;

/** `?direct=` is a one-shot seed: drop it from the URL so a reload cannot undo a later choice. */
function stripDirectParam(): void {
  try {
    const url = new URL(window.location.href);
    if (!url.searchParams.has("direct")) return;
    url.searchParams.delete("direct");
    window.history.replaceState(window.history.state, "", `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // no history API: the param just stays
  }
}

function read(): boolean {
  if (value === null) {
    if (typeof window === "undefined") return true;
    value = phoneDirectEnabled(window.location.search, storage());
    try {
      memoryOnly = (storage()?.getItem(PHONE_DIRECT_KEY) !== "0") !== value;
    } catch {
      memoryOnly = true;
    }
    stripDirectParam();
  }
  return value;
}

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== PHONE_DIRECT_KEY) return;
  let next: boolean;
  try {
    next = e.key === null ? true : e.newValue !== "0";
  } catch {
    return;
  }
  if (next === value) return;
  value = next;
  notify();
}

/** The current value (non-reactive). */
export function getPhoneDirectPref(): boolean {
  return read();
}

/** Turn the pref on or off: remembered when storage allows, live either way. */
export function setPhoneDirectPref(on: boolean): void {
  read();
  value = on;
  const s = storage();
  try {
    if (on) s?.removeItem(PHONE_DIRECT_KEY);
    else s?.setItem(PHONE_DIRECT_KEY, "0");
    memoryOnly = s === null;
  } catch {
    memoryOnly = true;
  }
  notify();
}

function subscribe(cb: () => void): () => void {
  subs.add(cb);
  if (!listening && typeof window !== "undefined") {
    window.addEventListener("storage", onStorage);
    listening = true;
  }
  return () => {
    subs.delete(cb);
    if (subs.size === 0 && listening && typeof window !== "undefined") {
      window.removeEventListener("storage", onStorage);
      listening = false;
    }
    // Nobody is showing it: re-seed from the URL and storage next time (storage is the truth).
    if (subs.size === 0 && !memoryOnly) value = null;
  };
}

/** `[on, set]`: reactive over the store; the initial value honours `?direct=1|0`. */
export function usePhoneDirectPref(): [boolean, (on: boolean) => void] {
  const on = useSyncExternalStore(subscribe, read, () => true);
  const set = useCallback((v: boolean) => setPhoneDirectPref(v), []);
  return [on, set];
}

/** Test seam: forget the cached value so the next read re-seeds from the URL and storage. */
export function resetPhoneDirectPrefForTest(): void {
  value = null;
  memoryOnly = false;
}

// KBDSUGG - "Keyboard suggestions": a second, separate live pref. A stored "off" means the
// operator asked the phone's direct-typing proxy to suppress the keyboard's suggestion strip
// (applied on Android only, see `effectiveVariant`); absent or anything else means On. The
// stored value is only that choice, never typed text.

export const PHONE_SUGGEST_KEY = "kb.term.phoneSuggest";

let suggestOff: boolean | null = null;
let suggestMemoryOnly = false;
const suggestSubs = new Set<() => void>();
let suggestListening = false;

function readSuggest(): boolean {
  if (suggestOff === null) {
    try {
      suggestOff = storage()?.getItem(PHONE_SUGGEST_KEY) === "off";
    } catch {
      suggestOff = false;
    }
  }
  return suggestOff;
}

function onSuggestStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== PHONE_SUGGEST_KEY) return;
  const next = e.key === null ? false : e.newValue === "off";
  if (next === suggestOff) return;
  suggestOff = next;
  for (const s of [...suggestSubs]) s();
}

/** True when keyboard suggestions are turned Off (non-reactive). */
export function getPhoneSuggestOff(): boolean {
  return readSuggest();
}

/** Turn the suggestion strip suppression on (`off` true) or back to the default; live either way. */
export function setPhoneSuggestOff(off: boolean): void {
  readSuggest();
  suggestOff = off;
  const s = storage();
  try {
    if (off) s?.setItem(PHONE_SUGGEST_KEY, "off");
    else s?.removeItem(PHONE_SUGGEST_KEY);
    suggestMemoryOnly = s === null;
  } catch {
    suggestMemoryOnly = true;
  }
  for (const f of [...suggestSubs]) f();
}

function subscribeSuggest(cb: () => void): () => void {
  suggestSubs.add(cb);
  if (!suggestListening && typeof window !== "undefined") {
    window.addEventListener("storage", onSuggestStorage);
    suggestListening = true;
  }
  return () => {
    suggestSubs.delete(cb);
    if (suggestSubs.size === 0 && suggestListening && typeof window !== "undefined") {
      window.removeEventListener("storage", onSuggestStorage);
      suggestListening = false;
    }
    if (suggestSubs.size === 0 && !suggestMemoryOnly) suggestOff = null;
  };
}

/** `[off, set]`: reactive over the store. */
export function usePhoneSuggestOff(): [boolean, (off: boolean) => void] {
  const off = useSyncExternalStore(subscribeSuggest, readSuggest, () => false);
  const set = useCallback((v: boolean) => setPhoneSuggestOff(v), []);
  return [off, set];
}

/** Test seam: forget the cached value so the next read re-seeds from storage. */
export function resetPhoneSuggestForTest(): void {
  suggestOff = null;
  suggestMemoryOnly = false;
}
