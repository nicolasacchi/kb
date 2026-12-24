// BPH-B2 - the same-origin client error beacon.
//
// A consumer of the BPH-A1 error sink (`addErrorSink`): every reported failure is POSTed to
// the operator's own daemon (`POST /api/client-errors`, kept only in memory there) so a
// blank page on a remote device is known within seconds. Rules, all pinned by tests:
//  - never throws and never awaits in the caller (fire and forget);
//  - never reports its own failure (a rejected fetch is swallowed, no loop);
//  - the same fingerprint is sent at most once per DEBOUNCE_MS, and at most MAX_BEACONS
//    posts leave one page load;
//  - `path` is the pathname only (query and hash are cut here and again on the server).
// The server owns the closed field set and the secrets scrub; this side sends only what
// the sink already holds.

import { addErrorSink, type ClientError } from "./errorSink";

export const BEACON_URL = "/api/client-errors";
export const MAX_BEACONS = 10;
export const DEBOUNCE_MS = 30_000;

const lastSent = new Map<string, number>();
let sent = 0;
let installed: (() => void) | null = null;

/// Pathname only: cut at the first `?` or `#`.
export function pathOnly(path: string): string {
  const i = path.search(/[?#]/);
  return i === -1 ? path : path.slice(0, i);
}

/// `TypeError: x is undefined` -> `TypeError`; anything else -> "".
function nameOf(e: ClientError): string {
  const head = (e.stack.split("\n", 1)[0] ?? "").trim();
  const m = /^([A-Za-z_$][\w$]*):/.exec(head);
  return m ? m[1] : "";
}

/// A coarse browser family from the user agent (never the raw string).
export function uaFamily(ua: string): string {
  if (/Edg(e|A|iOS)?\//.test(ua)) return "edge";
  if (/SamsungBrowser\//.test(ua)) return "samsung";
  if (/Firefox\/|FxiOS\//.test(ua)) return "firefox";
  if (/Chrome\/|CriOS\//.test(ua)) return "chrome";
  if (/Safari\//.test(ua)) return "safari";
  return "other";
}

/// The client-side fingerprint used only for debouncing; the server computes its own.
function debounceKey(e: ClientError): string {
  const firstFrame = e.stack.split("\n").find((l) => /^\s*at |@/.test(l)) ?? e.message;
  return `${e.kind}|${e.label}|${nameOf(e)}|${firstFrame.trim()}`;
}

export function toBeaconBody(e: ClientError): Record<string, string> {
  let ua = "";
  try {
    ua = navigator.userAgent;
  } catch {
    // no navigator
  }
  return {
    kind: e.kind,
    label: e.label,
    name: nameOf(e),
    message: e.message,
    stack: e.stack,
    build_sha: e.build,
    path: pathOnly(e.path),
    ua_family: uaFamily(ua),
  };
}

/// Send one report if the debounce and the cap allow it. Never throws.
export function beacon(e: ClientError): void {
  try {
    if (sent >= MAX_BEACONS) return;
    const key = debounceKey(e);
    const prev = lastSent.get(key);
    if (prev !== undefined && e.at - prev < DEBOUNCE_MS) return;
    lastSent.set(key, e.at);
    sent += 1;
    // Fire and forget. The catch keeps a failed post from becoming an unhandled rejection,
    // which the window handler would report, which would post again.
    void fetch(BEACON_URL, {
      method: "POST",
      keepalive: true,
      headers: { "content-type": "application/json" },
      body: JSON.stringify(toBeaconBody(e)),
    }).catch(() => {});
  } catch {
    // a failing beacon must never become a second error
  }
}

/// Wire the beacon to the sink once. Returns the unsubscribe (a second call is a no-op).
export function installClientErrorBeacon(): () => void {
  if (installed) return installed;
  const off = addErrorSink(beacon);
  installed = () => {
    off();
    installed = null;
  };
  return installed;
}

/// Test-only reset.
export function __resetBeacon(): void {
  lastSent.clear();
  sent = 0;
  if (installed) installed();
}
