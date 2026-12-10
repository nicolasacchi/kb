import { useCallback, useEffect, useState } from "react";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { useIsMobile } from "../../hooks/useIsMobile";
import type { DaemonStatus } from "../../api/sse";
import { Icon } from "@kb/ui/icons";

// E1 — has any daemon actually CONNECTED yet? The latch the banner gates on.
// True iff some daemon's per-daemon phase is anything but `disconnected`. The
// empty initial snapshot and the synchronous connectOne `connected:false`
// snapshot both yield false, so this never flips true before a real connection
// (the bug that flashed the banner on load).
export function anyDaemonConnected(daemons: DaemonStatus[]): boolean {
  return daemons.some((d) => d.phase !== "disconnected");
}

// Show the banner only once we've BEEN connected and are now disconnected.
export function daemonBannerVisible(
  phase: DaemonStatus["phase"],
  everConnected: boolean,
): boolean {
  return phase === "disconnected" && everConnected;
}

// CT — how long the disconnected state must hold before the banner actually
// renders. A reload/tab-throttle/brief network blip flickers `disconnected`
// for well under this and should never flash the banner; a real outage
// holds past it.
export const BANNER_GRACE_MS = 3000;

// Delays a transition to `true` by `graceMs`; a transition to `false` (the
// connection recovered) takes effect IMMEDIATELY — no grace on the way
// down. Extracted from the component below so the setTimeout mechanics are
// testable with fake timers independent of the SSE plumbing.
export function useGracePeriod(active: boolean, graceMs: number): boolean {
  const [shown, setShown] = useState(false);
  useEffect(() => {
    if (!active) {
      setShown(false);
      return;
    }
    const t = setTimeout(() => setShown(true), graceMs);
    return () => clearTimeout(t);
  }, [active, graceMs]);
  return shown;
}

// PH2SHELLB — the banner's visibility as a hook, so the newer-version notice can yield to it: on a
// phone only ONE banner row shows, and "the daemon is down" wins over "a newer version is deployed".
export function useDaemonDown(): boolean {
  const status = useDaemonStatus();
  const [everConnected, setEverConnected] = useState(false);

  useEffect(() => {
    if (anyDaemonConnected(status.daemons)) setEverConnected(true);
  }, [status.daemons]);

  // CT — the raw predicate is gated behind a 3s grace period so a blip
  // (a reload, a throttled background tab, a momentary network drop)
  // never flashes the banner; only a disconnect that HOLDS earns it.
  const wantsToShow = daemonBannerVisible(status.phase, everConnected);
  return useGracePeriod(wantsToShow, BANNER_GRACE_MS);
}

// DKSHELLB — the fixed banner rows publish their stacked height. While any banner row shows, the root carries
// `data-kb-banner` and `--notices-h` (the summed rendered heights, px) so the body starts below them; both are
// removed when the last row leaves (0px, never stale). Two components register (the daemon-down banner and the
// app-slot newer-version notice), each with its own grace timing, so the registry is keyed. A phone row is one
// 44 px row, which is exactly the margin the phone stylesheet already applies. The daemon-down height is also
// published alone as `--notices-daemon-h` so the newer-version notice stacks under it instead of overlapping.
// The values are measured (ResizeObserver) rather than a fixed token: a banner may wrap on a narrow desktop.
export type NoticeKey = "daemon" | "build";
const tracked = new Map<NoticeKey, HTMLElement>();
let noticeObserver: ResizeObserver | null = null;

function publishNotices(): void {
  const root = document.documentElement;
  if (tracked.size === 0) {
    delete root.dataset.kbBanner;
    root.style.removeProperty("--notices-h");
    root.style.removeProperty("--notices-daemon-h");
    return;
  }
  let sum = 0;
  for (const el of tracked.values()) sum += Math.ceil(el.getBoundingClientRect().height);
  const daemon = tracked.get("daemon");
  root.dataset.kbBanner = "";
  root.style.setProperty("--notices-h", `${sum}px`);
  if (daemon) root.style.setProperty("--notices-daemon-h", `${Math.ceil(daemon.getBoundingClientRect().height)}px`);
  else root.style.removeProperty("--notices-daemon-h");
}

function registerNotice(key: NoticeKey, el: HTMLElement): void {
  tracked.set(key, el);
  if (typeof ResizeObserver !== "undefined") {
    noticeObserver ??= new ResizeObserver(publishNotices);
    noticeObserver.observe(el);
  }
  publishNotices();
}

function unregisterNotice(key: NoticeKey): void {
  const el = tracked.get(key);
  if (el) noticeObserver?.unobserve(el);
  tracked.delete(key);
  publishNotices();
}

/// A callback ref for a banner row: attach it to the element and the row counts toward `--notices-h`. Pass
/// `null`-returning behaviour by simply not attaching it (a portaled in-flow notice does not count).
export function useNoticeRef(key: NoticeKey): (el: HTMLElement | null) => void {
  return useCallback(
    (el: HTMLElement | null) => {
      if (el) registerNotice(key, el);
      else unregisterNotice(key);
    },
    [key],
  );
}

// E1 — a slim, full-width alert when the live SSE link to the daemon drops.
// Connection loss was previously silent except the StatusBar's small pulse, so
// a reader watching a stale page had no idea the daemon went away. The SSE
// manager auto-reconnects (resync), so the banner clears itself on recovery.
//
// Gated on "ever connected" so it never flashes during the initial connect
// window (and "lost connection" is only true once we had one). The gate keys
// on a real per-daemon CONNECTED signal — `daemons.some(d => not disconnected)`
// — NOT the aggregate `phase`: the aggregate is `idle` for BOTH "connected and
// quiet" and "never connected yet" (empty snapshots), and connectOne emits a
// `connected:false` snapshot synchronously on start, so gating on the aggregate
// phase would flip the latch true on the first idle render and flash the banner.
export default function DaemonDownBanner() {
  const status = useDaemonStatus();
  const visible = useDaemonDown();
  const phone = useIsMobile();
  const noticeRef = useNoticeRef("daemon");

  if (!visible) return null;

  if (phone) {
    // One 44 px row: the short word, the full sentence for assistive tech.
    const sentence = `Lost connection to the daemon — reconnecting… Content may be stale.${
      status.authSuspect ? " Your session may have expired — reload to sign in." : ""
    }`;
    return (
      <div ref={noticeRef} className="kb-daemon-down" role="alert" aria-label={sentence}>
        <Icon.Warn aria-hidden="true" />
        <span>Offline, reconnecting</span>
        {status.authSuspect && <a href={window.location.href}>reload to sign in</a>}
      </div>
    );
  }

  return (
    <div ref={noticeRef} className="kb-daemon-down" role="alert">
      <Icon.Warn />
      <span>
        Lost connection to the daemon — reconnecting… Content may be stale.
        {status.authSuspect && (
          <>
            {" "}Your session may have expired —{" "}
            <a href={window.location.href}>reload to sign in</a>.
          </>
        )}
      </span>
    </div>
  );
}
