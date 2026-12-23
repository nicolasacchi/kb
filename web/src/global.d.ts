/// <reference types="vite/client" />

// Git commit this SPA bundle was built from, injected at build time by
// `vite.config.ts` (`define`). Compared against the daemon's
// `/api/identity` `build_sha` to detect a stale-daemon/fresh-bundle drift.
// `"unknown"` when the build ran outside a git checkout.
declare const __KB_BUILD_SHA__: string;

// BPH-A1: hooks the classic boot guard in index.html installs before the bundle runs.
interface Window {
  /// Show the static crash card (a sibling of #root). Present once the guard has run.
  __kbShowCrash?: (info: { kind?: string; label?: string; message?: string; stack?: string; build?: string }) => void;
  /// Stand the guard down; called by main.tsx after the first commit.
  __kbBooted?: (build?: string) => void;
  __kbBuild?: string;
}
