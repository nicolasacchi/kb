// NOTIFYWIRE - an honest answer to "can this page raise a system notification".
// Pure and side-effect free: it never constructs a Notification (on desktop a
// probe with permission granted would pop a real one) and never asks for
// permission. The app has one service worker, and registers it only for push
// messages (`terminal/push/`); that registration is what makes the "needs-sw"
// class usable.

export type NotifySupport = "unsupported" | "needs-sw" | "ok";

/** The one sentence the toggle shows when system notifications cannot work. */
export const UNSUPPORTED_CAPTION =
  "System notifications are not available in this browser; you will still get the in-app banner and tab title";

let memo: NotifySupport | null = null;
let broken = false;

/**
 * The static test chosen: Android Chrome-family browsers (user agent says
 * Android and is not Firefox) expose `Notification` but throw "Illegal
 * constructor" from `new Notification()`; only `registration.showNotification`
 * works there. Everything else with a `Notification` global is `ok`. The
 * static answer is memoised per page load; a constructor failure seen at
 * runtime (`markNotifyConstructorBroken`) demotes `ok` to `needs-sw`.
 */
export function notifySupport(): NotifySupport {
  if (typeof Notification === "undefined") return "unsupported";
  if (memo === null) {
    const ua = typeof navigator !== "undefined" ? (navigator.userAgent ?? "") : "";
    memo = /Android/i.test(ua) && !/Firefox|Fennec/i.test(ua) ? "needs-sw" : "ok";
  }
  return memo === "ok" && broken ? "needs-sw" : memo;
}

/** The host saw `new Notification()` throw once: never retry, show the honest state. */
export function markNotifyConstructorBroken(): void {
  broken = true;
}

/** The service worker registration, when this browser has push messages on. */
export async function findSwRegistration(): Promise<ServiceWorkerRegistration | null> {
  try {
    if (typeof navigator === "undefined" || navigator.serviceWorker === undefined) return null;
    return (await navigator.serviceWorker.getRegistration()) ?? null;
  } catch {
    return null;
  }
}

export function __resetNotifySupport(): void {
  memo = null;
  broken = false;
}
