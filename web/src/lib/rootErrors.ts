// BPH-A1 - the root-level failure handlers main.tsx wires up.
//
// Three layers end every root failure on a visible card (docs/architecture-invariants.md
// #32): the classic boot guard in index.html (before React exists), the shell boundary
// around everything in main.tsx (a React fallback, ShellCrashCard), and these createRoot
// handlers for whatever React still gives up on (it unmounts the root, so the card is the
// static one from index.html, a sibling of #root, filled via textContent only).

import { buildSha, describeThrown, reportClientError } from "./errorSink";
import { recordRootCrash } from "./safeMode";

type Info = { componentStack?: string | null; errorBoundary?: unknown };

function labelOf(info: Info | undefined): string {
  const b = info?.errorBoundary as { props?: { label?: unknown } } | undefined;
  return typeof b?.props?.label === "string" ? b.props.label : "route";
}

/// An error no boundary caught: React unmounts the root. Report it, count it toward
/// automatic safe mode, and show the static card.
export function onUncaughtError(error: unknown, info?: Info): void {
  const { message, stack } = describeThrown(error);
  reportClientError({ kind: "root", label: "uncaught", message, stack: `${stack}${info?.componentStack ?? ""}` });
  recordRootCrash();
  try {
    window.__kbShowCrash?.({ kind: "root", label: "uncaught", message, stack, build: buildSha() });
  } catch {
    // the card is best effort; the report above already happened
  }
}

/// An error a boundary caught (route, region or shell): report it with the boundary's label.
export function onCaughtError(error: unknown, info?: Info): void {
  const { message, stack } = describeThrown(error);
  reportClientError({ kind: "boundary", label: labelOf(info), message, stack: `${stack}${info?.componentStack ?? ""}` });
}

/// React recovered by itself (a hydration or concurrent-render retry): log only.
export function onRecoverableError(error: unknown, info?: Info): void {
  const { message, stack } = describeThrown(error);
  reportClientError({ kind: "root", label: "recoverable", message, stack: `${stack}${info?.componentStack ?? ""}` });
}

/// Window-level failures after the app booted (before it, the boot guard owns them).
/// They are reported, never shown: an unhandled rejection in one fetch is not a crash.
export function installWindowErrorReporting(): () => void {
  const onError = (ev: ErrorEvent) => {
    // Resource load errors are not ErrorEvents with a message; skip them.
    if (!ev.message && !ev.error) return;
    const { message, stack } = describeThrown(ev.error ?? ev.message);
    reportClientError({ kind: "window", label: "error", message, stack });
  };
  const onRejection = (ev: PromiseRejectionEvent) => {
    const { message, stack } = describeThrown(ev.reason);
    reportClientError({ kind: "unhandledrejection", label: "promise", message, stack });
  };
  window.addEventListener("error", onError);
  window.addEventListener("unhandledrejection", onRejection);
  return () => {
    window.removeEventListener("error", onError);
    window.removeEventListener("unhandledrejection", onRejection);
  };
}

/// First commit happened: stand the boot guard down.
export function markBooted(): void {
  try {
    window.__kbBooted?.(buildSha());
  } catch {
    // nothing to stand down
  }
}
