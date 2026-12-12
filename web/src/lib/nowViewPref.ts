// GLANCE3 - the browser-local choice between the Now band's two renderings. Not a daemon pref: it is how THIS
// browser likes to read the page. Default "folder"; every storage failure degrades to the default.

import type { StorageLike } from "../terminal/hub/termPrefs";

export type NowView = "folder" | "state";

export const NOW_VIEW_KEY = "kb-now-view";
export const DEFAULT_NOW_VIEW: NowView = "folder";

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function getNowView(store: StorageLike | null = defaultStore()): NowView {
  if (store === null) return DEFAULT_NOW_VIEW;
  try {
    return store.getItem(NOW_VIEW_KEY) === "state" ? "state" : DEFAULT_NOW_VIEW;
  } catch {
    return DEFAULT_NOW_VIEW;
  }
}

export function setNowView(view: NowView, store: StorageLike | null = defaultStore()): void {
  if (store === null) return;
  try {
    if (view === DEFAULT_NOW_VIEW) store.removeItem(NOW_VIEW_KEY);
    else store.setItem(NOW_VIEW_KEY, view);
  } catch {
    // quota / private mode: a convenience, never an error.
  }
}
