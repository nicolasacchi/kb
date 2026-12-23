import type { ReactNode } from "react";
import { useLocation } from "react-router-dom";
import ErrorBoundary from "./ErrorBoundary";
import { clearDegradedHost, reportDegradedHost } from "../lib/degradedHosts";
import { toast } from "../lib/toast";

// BPH-A1 - the boundary every app-wide region in app.tsx sits in.
//
// A throw in a region (Header, tab bar, notifications, ...) used to unmount the whole
// React root: a blank page. Now the region alone degrades: `fallback` renders in its
// place (`null` only for invisible hosts), the failure joins the degraded-hosts store
// (shown on the status pill, the phone More mark and the NavSheet status row), and a
// single toast says so once per label. Navigation clears the boundary (`resetKey`, via
// componentDidUpdate, never a React `key` - invariant #32) and the region retries.
//
// `label` is the stable name used in the console line, the error sink and the warning
// text. The structural test (app.boundaries.test.ts) requires every app-wide host in
// app.tsx to sit in one of these.

const toasted = new Set<string>();

export default function HostBoundary({
  label,
  fallback = null,
  children,
}: {
  label: string;
  fallback?: ReactNode;
  children: ReactNode;
}) {
  const { pathname } = useLocation();
  return (
    <ErrorBoundary
      label={label}
      resetKey={pathname}
      fallback={fallback}
      onCaught={(error) => {
        reportDegradedHost(label, error);
        if (!toasted.has(label)) {
          toasted.add(label);
          toast.err(`Part of the page failed to load (${label}). Reload to retry.`);
        }
      }}
      onReset={() => clearDegradedHost(label)}
    >
      {children}
    </ErrorBoundary>
  );
}

/// Test-only reset of the once-per-label toast memory.
export function __resetHostToasts(): void {
  toasted.clear();
}
