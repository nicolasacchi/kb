// BPH-A1 - the client error sink seam.
//
// Every layer that can see the SPA fail (the boot guard, the shell boundary,
// the region boundaries, createRoot's error options, window error and
// unhandledrejection listeners) reports through `reportClientError`. Today the
// sink keeps a bounded in-memory ring and writes one console line; a later unit
// adds the network beacon behind this same function (`addErrorSink`), so no
// caller changes. Nothing here may throw: it runs while the app is failing.
//
// Privacy: `message` and `stack` are what the browser produced; `path` is the
// pathname only (never the query string or hash, which can carry a search term).

import { routePath } from "../terminal/hub/scopeHere";

export type ClientErrorKind = "root" | "boundary" | "window" | "unhandledrejection" | "boot";

export interface ClientError {
  kind: ClientErrorKind;
  /// Which layer or region reported it ("shell", "header", "notify", "recoverable", ...).
  label: string;
  message: string;
  stack: string;
  /// `location.pathname` at report time.
  path: string;
  /// The bundle's build sha, or "unknown".
  build: string;
  /// Epoch milliseconds.
  at: number;
}

export type ClientErrorInput = Omit<ClientError, "path" | "build" | "at" | "message" | "stack"> & {
  message?: unknown;
  stack?: unknown;
  path?: string;
  build?: string;
};

/// Ring capacity: the card and the beacon only ever need the last few.
export const MAX_CLIENT_ERRORS = 20;
const MAX_TEXT = 4000;

const ring: ClientError[] = [];
const sinks = new Set<(e: ClientError) => void>();

export function buildSha(): string {
  try {
    return typeof __KB_BUILD_SHA__ === "string" ? __KB_BUILD_SHA__ : "unknown";
  } catch {
    return "unknown";
  }
}

function clip(s: unknown): string {
  const t = typeof s === "string" ? s : s == null ? "" : String(s);
  return t.length > MAX_TEXT ? `${t.slice(0, MAX_TEXT)}...` : t;
}

/// Pull a message and a stack out of whatever was thrown (an Error, a string, anything).
export function describeThrown(thrown: unknown): { message: string; stack: string } {
  if (thrown instanceof Error) return { message: clip(thrown.message || thrown.name), stack: clip(thrown.stack) };
  if (thrown && typeof thrown === "object") {
    const o = thrown as { message?: unknown; stack?: unknown };
    if (typeof o.message === "string") return { message: clip(o.message), stack: clip(o.stack) };
  }
  return { message: clip(thrown), stack: "" };
}

function pathname(): string {
  try {
    return routePath();
  } catch {
    return "";
  }
}

/// Record a client-side failure. Never throws.
export function reportClientError(input: ClientErrorInput): ClientError {
  const entry: ClientError = {
    kind: input.kind,
    label: input.label,
    message: clip(input.message),
    stack: clip(input.stack),
    path: input.path ?? pathname(),
    build: input.build ?? buildSha(),
    at: Date.now(),
  };
  try {
    ring.push(entry);
    while (ring.length > MAX_CLIENT_ERRORS) ring.shift();
    console.error(`[kb] client error (${entry.kind}/${entry.label}):`, entry.message);
  } catch {
    // a failing console must not turn an error report into a second error
  }
  for (const s of sinks) {
    try {
      s(entry);
    } catch {
      // one broken sink never blocks the others
    }
  }
  return entry;
}

/// Register an extra consumer (the network beacon, later). Returns the unsubscribe.
export function addErrorSink(fn: (e: ClientError) => void): () => void {
  sinks.add(fn);
  return () => {
    sinks.delete(fn);
  };
}

/// The ring, oldest first. A copy: callers cannot mutate the store.
export function recentClientErrors(): ClientError[] {
  return ring.slice();
}

/// The text the crash card's "Copy details" button puts on the clipboard.
export function formatErrorDetails(e: Pick<ClientError, "kind" | "label" | "message" | "stack" | "path" | "build">): string {
  return [
    `kb client error (${e.kind}/${e.label})`,
    `build: ${e.build}`,
    `path: ${e.path}`,
    `message: ${e.message}`,
    e.stack ? `stack:\n${e.stack}` : "",
  ]
    .filter((l) => l !== "")
    .join("\n");
}

/// Test-only reset.
export function __resetErrorSink(): void {
  ring.length = 0;
  sinks.clear();
}
