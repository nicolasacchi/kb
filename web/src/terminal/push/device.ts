// This browser as a device that gets push messages: whether it can, how it subscribes, and what it remembers.
//
// The subscription lives in the browser and its copy in the daemon. What is stored here (`kb-term-push`) is only the
// id it got there, the address it registered and its own choice, so that a subscription the browser renewed by
// itself is registered again the next time kb is open (`keepSubscribed`).

import { fetchPush, registerPush, removePush } from "./pushApi";

export const WORKER_URL = "/push-sw.js";
export const PUSH_KEY = "kb-term-push";

/** `install`: iPhone and iPad give it only to a web app on the Home Screen. */
export type PushSupport = "ok" | "install" | "insecure" | "none";

const isApplePhone = (nav: Navigator): boolean =>
  /iPhone|iPad|iPod/.test(nav.userAgent) || (/Macintosh/.test(nav.userAgent) && nav.maxTouchPoints > 1);

export function pushSupport(): PushSupport {
  if (!window.isSecureContext) return "insecure";
  const has = (where: object, what: string): boolean => what in where;
  if (has(navigator, "serviceWorker") && has(window, "PushManager") && has(window, "Notification")) return "ok";
  return isApplePhone(navigator) ? "install" : "none";
}

/** `Chrome on Android`: what the list of devices calls this one. */
export function deviceName(nav: Navigator = navigator): string {
  const ua = nav.userAgent;
  const browser = /Edg/.test(ua)
    ? "Edge"
    : /Firefox|FxiOS/.test(ua)
      ? "Firefox"
      : /SamsungBrowser/.test(ua)
        ? "Samsung Internet"
        : /Chrome|Chromium|CriOS/.test(ua)
          ? "Chrome"
          : /Safari/.test(ua)
            ? "Safari"
            : "A browser";
  const system = /Android/.test(ua)
    ? "Android"
    : /iPhone|iPod/.test(ua)
      ? "iPhone"
      : isApplePhone(nav)
        ? "iPad"
        : /Mac OS X/.test(ua)
          ? "Mac"
          : /Windows/.test(ua)
            ? "Windows"
            : /Linux/.test(ua)
              ? "Linux"
              : null;
  return system === null ? browser : `${browser} on ${system}`;
}

export interface Registered {
  readonly id: string;
  readonly endpoint: string;
  readonly finished: boolean;
}

export function registered(): Registered | null {
  try {
    const v = JSON.parse(window.localStorage.getItem(PUSH_KEY) ?? "null") as Partial<Registered> | null;
    if (typeof v?.id !== "string" || typeof v.endpoint !== "string") return null;
    return { id: v.id, endpoint: v.endpoint, finished: v.finished === true };
  } catch {
    return null;
  }
}

function remember(r: Registered | null): void {
  try {
    if (r === null) window.localStorage.removeItem(PUSH_KEY);
    else window.localStorage.setItem(PUSH_KEY, JSON.stringify(r));
  } catch {
    // Without storage the device is on, but looks off here after a reload.
  }
}

/** The reader said no, or the browser did. */
export class PushDenied extends Error {}

function keyBytes(base64url: string): Uint8Array<ArrayBuffer> {
  const text = atob(base64url.replace(/-/g, "+").replace(/_/g, "/"));
  const out = new Uint8Array(text.length);
  for (let i = 0; i < text.length; i += 1) out[i] = text.charCodeAt(i);
  return out;
}

const sameBytes = (a: ArrayBuffer | null | undefined, b: Uint8Array): boolean => {
  if (!a || a.byteLength !== b.length) return false;
  const x = new Uint8Array(a);
  return b.every((v, i) => v === x[i]);
};

/** The browser's subscription for the daemon's key: the one it has, or a new one. */
async function subscribe(worker: ServiceWorkerRegistration, publicKey: string): Promise<PushSubscription> {
  const key = keyBytes(publicKey);
  const has = await worker.pushManager.getSubscription();
  if (has !== null) {
    if (sameBytes(has.options.applicationServerKey, key)) return has;
    // For another daemon, or for a key that is gone: it would never bring anything.
    await has.unsubscribe();
  }
  return worker.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
}

async function register(subscription: PushSubscription, finished: boolean): Promise<Registered> {
  const { endpoint, keys } = subscription.toJSON();
  if (endpoint === undefined || keys?.p256dh === undefined || keys.auth === undefined) {
    throw new Error("the browser gave no usable subscription");
  }
  const id = await registerPush({ name: deviceName(), endpoint, p256dh: keys.p256dh, auth: keys.auth, finished });
  const now = { id, endpoint, finished };
  remember(now);
  return now;
}

/** From the reader's own click: the browser asks for the permission only then. `publicKey` is known already. */
export async function turnOn(publicKey: string, finished: boolean): Promise<Registered> {
  const permission = await Notification.requestPermission();
  if (permission !== "granted") throw new PushDenied(permission);
  const worker = await navigator.serviceWorker.register(WORKER_URL, { scope: "/" });
  await navigator.serviceWorker.ready;
  return register(await subscribe(worker, publicKey), finished);
}

/** The daemon first: a device it no longer knows gets nothing, whatever the browser keeps. */
export async function turnOff(): Promise<void> {
  const was = registered();
  if (was !== null) await removePush(was.id);
  remember(null);
  const worker = await navigator.serviceWorker.getRegistration("/").catch(() => undefined);
  const subscription = await worker?.pushManager.getSubscription().catch(() => null);
  await subscription?.unsubscribe().catch(() => false);
}

/** The daemon forgot this device (removed on another one, or a new state): off here too. */
export function forgotten(): void {
  remember(null);
}

/** Once when kb opens: a browser may renew or drop its subscription by itself. Silent; the next opening tries again. */
export async function keepSubscribed(): Promise<void> {
  const was = registered();
  if (was === null || pushSupport() !== "ok" || Notification.permission !== "granted") return;
  try {
    const worker = await navigator.serviceWorker.register(WORKER_URL, { scope: "/" });
    const has = await worker.pushManager.getSubscription();
    if (has !== null && has.endpoint === was.endpoint) return;
    const { public_key, devices } = await fetchPush();
    if (!devices.some((d) => d.id === was.id)) return forgotten();
    const now = await register(await subscribe(worker, public_key), was.finished);
    if (now.id !== was.id) await removePush(was.id);
  } catch {
    // Offline, or a browser that wants a click: see above.
  }
}
