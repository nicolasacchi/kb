// WINDOWS: a window of one group or project as an app of its own on a phone: an icon, an entry in the list of open
// apps, no address bar. Its pages stand under `/w/g/<id>/` or `/w/p/<name>/`, which is the base of the router there, so
// every page of kb works inside it and no link has to know. The daemon gives such a page a manifest of its own
// (`window_app.rs`), with that path as its scope.
//
// Going from kb to such an app and back is a page load: the browser reads the manifest of a page when it loads.

import { useSyncExternalStore } from "react";
import { appBase, appScope, scopeFrom, scopeKey, type Scope } from "./scopeHere";
import { toast } from "../../lib/toast";
import { HUB_PATH, UNPLACED_PROJECT } from "./termHub";

/** Where the service worker reads which windows are apps on this device (`public/push-sw.js`). */
export const APPS_CACHE = "kb-window-apps";
export const APPS_URL = "/window-apps";
/** An app that was not opened for so long may be gone: the page is not told when one is removed. */
const APP_KEPT_MS = 60 * 24 * 60 * 60 * 1000;

/** Encoded as the daemon does it: a browser compares the path with the scope letter by letter. */
const segment = (s: string): string => encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

/** Where the app of `scope` starts; null for what cannot be one. */
export function windowAppHref(scope: Scope): string | null {
  if ("group" in scope) return `/w/g/${scope.group}${HUB_PATH}`;
  const { project } = scope;
  // A path of steps or slashes would be another address.
  if (scopeFrom(project, null) === null || project === UNPLACED_PROJECT || ["/", ".", ".."].includes(project)) return null;
  return `/w/p/${segment(project)}${HUB_PATH}`;
}

/** This page runs as an app already, kb's own or that of a window. */
export function runsAsApp(): boolean {
  if ((window.navigator as Navigator & { standalone?: boolean }).standalone === true) return true;
  return typeof window.matchMedia === "function" && window.matchMedia("(display-mode: standalone), (display-mode: fullscreen)").matches;
}

/** This window runs as an app: a notification about its project or group can open it. */
export async function noteApp(now: number = Date.now()): Promise<void> {
  const scope = appScope();
  if (scope === null || !runsAsApp()) return;
  try {
    const cache = await globalThis.caches?.open(APPS_CACHE);
    if (!cache) return;
    const kept = await cache.match(APPS_URL);
    const was = (kept ? await kept.json().catch(() => null) : null) as Record<string, { base: string; at: number }> | null;
    const all = Object.entries(was ?? {}).filter(([, app]) => now - app.at < APP_KEPT_MS);
    await cache.put(APPS_URL, new Response(JSON.stringify({ ...Object.fromEntries(all), [scopeKey(scope)]: { base: appBase(), at: now } })));
  } catch {
    // The worker opens the terminal in the browser, as before.
  }
}

interface InstallPrompt extends Event {
  prompt(): Promise<unknown>;
}
export type Offer = "offered" | "installed" | "none";

let held: InstallPrompt | null = null;
let offer: Offer = "none";
const readers = new Set<() => void>();
function say(next: Offer, prompt: InstallPrompt | null): void {
  offer = next;
  held = prompt;
  for (const r of [...readers]) r();
}

/**
 * Once, before the first render. Nothing outside such an app: there the browser offers kb itself, in its own way.
 * The bare path of the app, typed by hand, goes to its terminals.
 */
export function startWindowApp(): void {
  if (appScope() === null) return;
  void noteApp();
  const { pathname, search, hash } = window.location;
  if (pathname === appBase() && window.history.state === null) window.history.replaceState(null, "", appBase() + HUB_PATH.slice(1) + search + hash);
  window.addEventListener("beforeinstallprompt", (e) => {
    // The page has a button for it.
    e.preventDefault();
    say("offered", e as InstallPrompt);
  });
  window.addEventListener("appinstalled", () => say("installed", null));
}

/** Whether the browser offers to install this window now. */
export const useOffer = (): Offer =>
  useSyncExternalStore(
    (r) => {
      readers.add(r);
      return () => readers.delete(r);
    },
    () => offer,
  );

/** The browser asks the operator. False when it offers nothing. An offer can be used once; the browser may make another. */
export function install(): boolean {
  const prompt = held;
  if (prompt === null) return false;
  say("none", null);
  void prompt.prompt().catch(() => undefined);
  return true;
}

/** Where the browser itself has the entry, for one that makes no offer to the page. Firefox never makes one. */
export const byHand = (): string =>
  /Firefox\//.test(window.navigator.userAgent)
    ? "the menu of Firefox, Add app to Home screen (or Install)."
    : "the menu of Chrome, Add to Home screen, Install. If Chrome says it is installed already, remove the icon of kb first and add it again after this one.";

/** The entry of the menus: install, where this page is that window and the browser offers it, else go there. */
export function putOnPhone(scope: Scope): void {
  if (scopeKey(appScope()) === scopeKey(scope)) {
    // Here already: to load the page again would look as if nothing happened.
    if (!install()) toast.info(`For the icon: ${byHand()}`);
    return;
  }
  const href = windowAppHref(scope);
  if (href !== null) window.location.assign(href);
}
