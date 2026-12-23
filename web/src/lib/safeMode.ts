// BPH-A1 - safe mode: a kill switch in the style of `?sse=direct`.
//
// Safe mode runs the app without its optional app-wide hosts: no terminal
// notifications, no terminal attention polling, no new-build notice, no
// cross-daemon sibling chip, and the SSE transport is forced direct (no
// SharedWorker; still ONE stream, invariant #24). Routes and the shell still
// work, so an operator can open the page that fixes the problem.
//
// Entry: `?safe=1` in the URL, the crash card's "Reload in safe mode" button,
// or automatically after `AUTO_SAFE_CRASHES` root crashes within
// `AUTO_SAFE_WINDOW_MS` (an installed phone app has no address bar, so the URL
// route is not enough). Exit: `?safe=0`, or the persistent strip's button.
//
// The flag lives in localStorage (`kb:safe`) so it survives the router
// rewriting the query and an installed-app relaunch; `seedSafeModeFromUrl` runs
// once from main.tsx BEFORE the router, like PHIN3's `seedPhoneDirectFromUrl`.
// No imports on purpose: this module must stay usable while everything else is
// broken, and `sse/transport.ts` reads it.

export const SAFE_KEY = "kb:safe";
export const CRASH_LOG_KEY = "kb:crashes";
/// Two root crashes inside one minute turn safe mode on.
export const AUTO_SAFE_CRASHES = 2;
export const AUTO_SAFE_WINDOW_MS = 60_000;
/// Cursors are not settings: dropping them would only force a full event replay.
const KEEP_PREFIX = "kb:lid:";

// Fallback for a browser that refuses storage (private mode): lives for this page only.
let memorySafe: boolean | null = null;

function ls(): Storage | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

function ss(): Storage | null {
  try {
    return globalThis.sessionStorage ?? null;
  } catch {
    return null;
  }
}

/// Whether safe mode is on right now. Cheap: reads storage each call.
export function isSafeMode(): boolean {
  if (memorySafe !== null) return memorySafe;
  try {
    const v = ls()?.getItem(SAFE_KEY);
    return v === "1" || v === "auto";
  } catch {
    return false;
  }
}

/// True when the flag was set by the crash counter rather than by the operator.
export function isAutoSafeMode(): boolean {
  try {
    return ls()?.getItem(SAFE_KEY) === "auto";
  } catch {
    return false;
  }
}

export function setSafeMode(on: boolean, auto = false): void {
  memorySafe = null;
  const store = ls();
  try {
    if (!store) throw new Error("no storage");
    if (on) store.setItem(SAFE_KEY, auto ? "auto" : "1");
    else store.removeItem(SAFE_KEY);
  } catch {
    memorySafe = on;
  }
}

/// Parse the `safe` query value: "1" on, "0" off, anything else no change.
export function parseSafeParam(value: string | null): boolean | null {
  if (value === "1") return true;
  if (value === "0") return false;
  return null;
}

/// Apply `?safe=1|0` from the current URL, then drop the param. Never throws.
export function seedSafeModeFromUrl(): void {
  try {
    const url = new URL(window.location.href);
    const want = parseSafeParam(url.searchParams.get("safe"));
    if (want === null) return;
    setSafeMode(want);
    if (!want) clearCrashLog();
    url.searchParams.delete("safe");
    window.history.replaceState(window.history.state, "", `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // no URL or history API: nothing to seed
  }
}

/// Leave safe mode and reload into the normal app.
export function exitSafeMode(): void {
  setSafeMode(false);
  clearCrashLog();
  try {
    window.location.reload();
  } catch {
    // nothing else to do
  }
}

function clearCrashLog(): void {
  try {
    ss()?.removeItem(CRASH_LOG_KEY);
  } catch {
    // ignore
  }
}

/// Pure core of the crash counter: the timestamps still inside the window, plus `now`.
export function crashWindow(prev: unknown, now: number): number[] {
  const kept = Array.isArray(prev)
    ? prev.filter((t): t is number => typeof t === "number" && Number.isFinite(t) && now - t >= 0 && now - t <= AUTO_SAFE_WINDOW_MS)
    : [];
  return [...kept, now];
}

/// Count one root crash. Returns true when this crash turned safe mode on automatically.
/// Never throws.
export function recordRootCrash(now: number = Date.now()): boolean {
  try {
    const store = ss();
    let prev: unknown = [];
    try {
      prev = JSON.parse(store?.getItem(CRASH_LOG_KEY) ?? "[]");
    } catch {
      prev = [];
    }
    const next = crashWindow(prev, now);
    try {
      store?.setItem(CRASH_LOG_KEY, JSON.stringify(next));
    } catch {
      // storage refused: the counter just never reaches the threshold
    }
    if (next.length >= AUTO_SAFE_CRASHES && !isSafeMode()) {
      setSafeMode(true, true);
      return true;
    }
  } catch {
    // a crash counter must never throw inside a crash handler
  }
  return false;
}

/// Whether a localStorage key is a kb setting that "Reset local settings" removes.
export function isResettableKey(key: string): boolean {
  if (key.startsWith(KEEP_PREFIX)) return false;
  return key.startsWith("kb:") || key.startsWith("kb.") || key.startsWith("kb-");
}

/// Remove every persisted kb setting (prefs, hub labels and pins, safe flag, ...) from this
/// browser. The daemon keeps nothing of these. Never throws; returns how many keys went.
export function resetLocalSettings(): number {
  let n = 0;
  memorySafe = null;
  try {
    const store = ls();
    if (store) {
      const keys: string[] = [];
      for (let i = 0; i < store.length; i++) {
        const k = store.key(i);
        if (k !== null && isResettableKey(k)) keys.push(k);
      }
      for (const k of keys) {
        store.removeItem(k);
        n++;
      }
    }
  } catch {
    // partial reset is still a reset
  }
  clearCrashLog();
  return n;
}

/// Test-only reset of the in-memory fallback.
export function __resetSafeModeMemory(): void {
  memorySafe = null;
}
