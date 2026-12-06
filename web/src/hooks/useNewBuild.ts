import { useCallback, useEffect, useRef, useState } from "react";
import { useDaemonStatus } from "./useDaemonStatus";
import { refreshIdentity } from "./useArtifactHost";
import { buildDrift } from "../lib/buildDrift";
import { baseSha } from "../lib/artifactHost";

/// Wait before the first re-read and between the two settle reads. A redeploy's new daemon
/// may serve before the proxy/tab have settled; two identical answers this far apart are
/// what we call settled.
export const SETTLE_MS = 2000;
/// Minimum gap between `visibilitychange`-driven re-reads.
export const VISIBILITY_THROTTLE_MS = 60_000;
/// Test seam: jsdom's `location` cannot be stubbed, so the click goes through this object.
export const pageActions = { reload: (): void => window.location.reload() };
export const DISMISS_KEY = "kb:newbuild-dismissed";

function bundleSha(): string {
  return typeof __KB_BUILD_SHA__ === "string" ? __KB_BUILD_SHA__ : "unknown";
}

let memoryDismissed: string | null = null;
function readDismissed(): string | null {
  try {
    return window.sessionStorage.getItem(DISMISS_KEY);
  } catch {
    return memoryDismissed;
  }
}
function writeDismissed(sha: string): void {
  memoryDismissed = sha;
  try {
    window.sessionStorage.setItem(DISMISS_KEY, sha);
  } catch {
    /* in-memory fallback above */
  }
}

export type NewBuild = { visible: boolean; daemonSha: string | null; dismiss: () => void };

/// "A newer version is deployed" detector. No stream, no timer loop: it re-reads the page
/// origin's `/api/identity` only on (a) the page's own daemon going disconnected then
/// connected, (b) a persisted `pageshow` (bfcache restore), (c) `visibilitychange` to
/// visible (throttled). A re-read must give the same sha twice, SETTLE_MS apart.
export function useNewBuild(): NewBuild {
  const status = useDaemonStatus();
  const [settled, setSettled] = useState<string | null>(null);
  const [dismissed, setDismissed] = useState<string | null>(readDismissed);
  const run = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const lastVisibility = useRef<number>(-Infinity);

  const recheck = useCallback(() => {
    const my = ++run.current;
    if (timer.current) clearTimeout(timer.current);
    const wait = (fn: () => void) => {
      timer.current = setTimeout(fn, SETTLE_MS);
    };
    wait(() => {
      void refreshIdentity().then((first) => {
        if (my !== run.current || !first?.build_sha) return;
        wait(() => {
          void refreshIdentity().then((second) => {
            if (my !== run.current || !second?.build_sha) return;
            if (second.build_sha === first.build_sha) setSettled(second.build_sha);
          });
        });
      });
    });
  }, []);

  // (a) the page's own daemon: disconnected -> connected.
  const own = status.daemons.find((d) => d.url === window.location.origin);
  const phase = own?.phase;
  const prevPhase = useRef<string | undefined>(undefined);
  useEffect(() => {
    if (prevPhase.current === "disconnected" && phase !== undefined && phase !== "disconnected") recheck();
    prevPhase.current = phase;
  }, [phase, recheck]);

  // (b) bfcache restore, (c) tab shown again.
  useEffect(() => {
    const onPageshow = (e: PageTransitionEvent) => {
      if (e.persisted) recheck();
    };
    const onVisibility = () => {
      if (document.visibilityState !== "visible") return;
      const now = Date.now();
      if (now - lastVisibility.current < VISIBILITY_THROTTLE_MS) return;
      lastVisibility.current = now;
      recheck();
    };
    window.addEventListener("pageshow", onPageshow);
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      window.removeEventListener("pageshow", onPageshow);
      document.removeEventListener("visibilitychange", onVisibility);
      run.current++;
      if (timer.current) clearTimeout(timer.current);
    };
  }, [recheck]);

  const drift = buildDrift(bundleSha(), settled) === "drift";
  const key = settled === null ? null : baseSha(settled);
  const visible = drift && key !== null && dismissed !== key;
  const dismiss = useCallback(() => {
    if (key === null) return;
    writeDismissed(key);
    setDismissed(key);
  }, [key]);
  return { visible, daemonSha: settled, dismiss };
}
