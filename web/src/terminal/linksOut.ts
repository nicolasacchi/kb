// Links that leave an installed app. On Android a browser opens the new tab of an app in a window over the app, and
// the terminal is gone until that window is closed. No page can ask it for a real tab: Firefox and Chrome both ignore
// an address that hands a link to themselves. Another browser can get it, and that one stands beside the app in the
// list of open apps. Off until it is chosen in Settings, for this browser only.

import { useSyncExternalStore } from "react";
import { runsAsApp } from "./hub/windowApp";

export interface OtherBrowser {
  readonly name: string;
  readonly pkg: string;
}
const FIREFOX: OtherBrowser = { name: "Firefox", pkg: "org.mozilla.firefox" };
const CHROME: OtherBrowser = { name: "Chrome", pkg: "com.android.chrome" };

/** The browser that can take the links of this one; null away from Android. */
export function otherBrowser(userAgent: string = window.navigator.userAgent): OtherBrowser | null {
  if (!/Android/.test(userAgent)) return null;
  return /Firefox\//.test(userAgent) ? CHROME : FIREFOX;
}

/**
 * The address that gives `url` to that browser. Android reads what follows the last `#`, so a fragment of `url` stays.
 * It names no address to fall back to: Firefox would load that one in the app itself. Where the browser is not
 * installed its page in the store opens.
 */
export function intentFor(url: string, to: OtherBrowser): string | null {
  let at: URL;
  try {
    at = new URL(url, window.location.href);
  } catch {
    return null;
  }
  const scheme = at.protocol.slice(0, -1);
  if (scheme !== "https" && scheme !== "http") return null;
  return `intent://${at.href.slice(at.protocol.length + 2)}#Intent;scheme=${scheme};action=android.intent.action.VIEW;package=${to.pkg};end`;
}

const KEY = "kb-term-links-out";
const readers = new Set<() => void>();

export function linksOut(): boolean {
  try {
    return window.localStorage.getItem(KEY) === "1";
  } catch {
    return false;
  }
}

export function setLinksOut(on: boolean): void {
  try {
    if (on) window.localStorage.setItem(KEY, "1");
    else window.localStorage.removeItem(KEY);
  } catch {
    // Quota or private mode: as it was.
  }
  for (const r of [...readers]) r();
}

export const useLinksOut = (): boolean =>
  useSyncExternalStore(
    (r) => {
      readers.add(r);
      return () => readers.delete(r);
    },
    linksOut,
  );

/** Going to such an address leaves the page where it is. */
const go = { to: (href: string): void => window.location.assign(href) };
/** Test seam: jsdom goes nowhere. */
export const goForTest = go;

/** Gives the link to the other browser. False: it is for the caller to open. */
export function leaveApp(url: string): boolean {
  if (!linksOut() || !runsAsApp()) return false;
  const to = otherBrowser();
  const href = to === null ? null : intentFor(url, to);
  if (href === null) return false;
  go.to(href);
  return true;
}

/** `window.open` for a new tab, with this choice before it. */
export function openTab(url: string): void {
  if (!leaveApp(url)) window.open(url, "_blank", "noopener,noreferrer");
}

/** Once: the links of the pages that open a new tab. Last in line, so a page that handles its own click keeps it. */
export function startLinksOut(): void {
  window.addEventListener("click", (e) => {
    if (e.defaultPrevented || e.button !== 0 || !(e.target instanceof Element)) return;
    const a = e.target.closest<HTMLAnchorElement>('a[href][target="_blank"]');
    if (a === null || a.hasAttribute("download")) return;
    if (leaveApp(a.href)) e.preventDefault();
  });
}
