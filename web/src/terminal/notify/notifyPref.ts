// TERMNOTIFY - the browser-local choices for OS notifications: whether they come
// (default off; every storage failure degrades to off) and what they say.

import type { StorageLike } from "../hub/termPrefs";

export const NOTIFY_KEY = "kb-term-notify";

function defaultStore(): StorageLike | null {
  try {
    return globalThis.localStorage ?? null;
  } catch {
    return null;
  }
}

export function getNotifyPref(store: StorageLike | null = defaultStore()): boolean {
  if (store === null) return false;
  try {
    return store.getItem(NOTIFY_KEY) === "1";
  } catch {
    return false;
  }
}

export function setNotifyPref(on: boolean, store: StorageLike | null = defaultStore()): void {
  if (store === null) return;
  try {
    if (on) store.setItem(NOTIFY_KEY, "1");
    else store.removeItem(NOTIFY_KEY);
  } catch {
    // quota / private mode: the pref is a convenience, never an error.
  }
}

/** What a system notification names: nothing, the project, or the terminal and its project. */
export const NOTIFY_SAYS = ["someone", "project", "name"] as const;
export type NotifySays = (typeof NOTIFY_SAYS)[number];
export const NOTIFY_SAYS_KEY = "kb-term-notify-says";
/** Where the service worker reads it (`public/push-sw.js`): it has no local storage. */
export const NOTIFY_SAYS_CACHE = "kb-notify-says";
export const NOTIFY_SAYS_URL = "/notify-says";

export function getNotifySays(store: StorageLike | null = defaultStore()): NotifySays {
  try {
    const raw = store?.getItem(NOTIFY_SAYS_KEY) ?? null;
    return NOTIFY_SAYS.find((s) => s === raw) ?? "name";
  } catch {
    return "name";
  }
}

export function setNotifySays(says: NotifySays, store: StorageLike | null = defaultStore()): void {
  try {
    if (says === "name") store?.removeItem(NOTIFY_SAYS_KEY);
    else store?.setItem(NOTIFY_SAYS_KEY, says);
  } catch {
    // Quota or private mode: as it was.
  }
  void tellWorker(says);
}

/** Without the Cache API there is no service worker either. */
async function tellWorker(says: NotifySays): Promise<void> {
  try {
    const cache = await globalThis.caches?.open(NOTIFY_SAYS_CACHE);
    await cache?.put(NOTIFY_SAYS_URL, new Response(says));
  } catch {
    // The worker goes on as before.
  }
}
