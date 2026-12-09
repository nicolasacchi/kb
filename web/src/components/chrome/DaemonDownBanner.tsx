import { useEffect, useState } from "react";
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

// PH2SHELLB — while a phone banner row is showing, the root carries `data-kb-banner` and the phone
// stylesheet pushes the body down by one row. Never set on a desktop width. Two components use it (the
// daemon-down banner and the newer-version notice), each with its own grace timing, so the attribute is
// reference-counted: it clears only when the last user lets go.
let bannerUsers = 0;
export function useBannerAttr(on: boolean): void {
  useEffect(() => {
    if (!on) return;
    const root = document.documentElement;
    bannerUsers += 1;
    root.dataset.kbBanner = "";
    return () => {
      bannerUsers = Math.max(0, bannerUsers - 1);
      if (bannerUsers === 0) delete root.dataset.kbBanner;
    };
  }, [on]);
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
  useBannerAttr(visible && phone);

  if (!visible) return null;

  if (phone) {
    // One 44 px row: the short word, the full sentence for assistive tech.
    const sentence = `Lost connection to the daemon — reconnecting… Content may be stale.${
      status.authSuspect ? " Your session may have expired — reload to sign in." : ""
    }`;
    return (
      <div className="kb-daemon-down" role="alert" aria-label={sentence}>
        <Icon.Warn aria-hidden="true" />
        <span>Offline, reconnecting</span>
        {status.authSuspect && <a href={window.location.href}>reload to sign in</a>}
      </div>
    );
  }

  return (
    <div className="kb-daemon-down" role="alert">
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
