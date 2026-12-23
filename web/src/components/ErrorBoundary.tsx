import { Component, type ErrorInfo, type ReactNode } from "react";
import EmptyState from "./EmptyState";

// F2 — route-level error boundary. A render/throw in any lazy route used to
// blank the entire SPA (no boundary existed anywhere). This catches it, keeps
// the app chrome (header / rails / SSE worker) alive, and offers a reload.
//
// `resetKey` (App passes the route path) clears a caught error when the route
// changes — but via componentDidUpdate, NOT a React `key`. Keying on the path
// would remount the whole route subtree on every in-session artifact nav,
// resetting Detail's panel/scroll state (the panels are designed to persist).
//
// BPH-A1: the boundary has three roles now: the route boundary (default
// EmptyState), a region boundary around one app-wide host (HostBoundary, which
// adds the degraded-hosts record), and the shell boundary in main.tsx that wraps
// everything including the providers (ShellCrashCard fallback). createRoot's
// onCaughtError reports every caught error to the client error sink with this
// boundary's `label`, so the boundary itself only logs to the console.
//
// `fallback` replaces the route EmptyState for a boundary around an app-wide
// host that has no view of its own (`fallback={null}` renders nothing): the
// terminal notifier sits outside the route boundary, so a throw there used to
// unmount the whole app. `label` names the boundary in the console line.
interface Props {
  resetKey?: string;
  fallback?: ReactNode;
  /// Fallback that needs the caught error (the shell boundary's crash card); wins over `fallback`.
  renderFallback?: (error: Error) => ReactNode;
  label?: string;
  /// BPH-A1: called once per caught error (never throws into React). The region boundaries
  /// (HostBoundary) record the failure in the degraded-hosts store from here; the shell
  /// boundary counts a root crash.
  onCaught?: (error: Error) => void;
  /// Called when `resetKey` clears a caught error (the region is retried).
  onReset?: () => void;
  children: ReactNode;
}
interface State {
  error: Error | null;
}

export default class ErrorBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    // Recoverable in the UI; log for debugging.
    console.error(`${this.props.label ?? "route"} error boundary:`, error, info.componentStack);
    try {
      this.props.onCaught?.(error);
    } catch {
      // reporting a failure must never become a second failure
    }
  }

  componentDidUpdate(prev: Props) {
    if (this.state.error && prev.resetKey !== this.props.resetKey) {
      this.setState({ error: null });
      try {
        this.props.onReset?.();
      } catch {
        // see onCaught
      }
    }
  }

  render() {
    if (this.state.error) {
      if (this.props.renderFallback) return this.props.renderFallback(this.state.error);
      if (this.props.fallback !== undefined) return this.props.fallback;
      return (
        <main className="body">
          <EmptyState
            title="Something went wrong"
            hint={
              this.state.error.message ||
              "An unexpected error crashed this view."
            }
            action={{
              label: "Reload",
              onClick: () => window.location.reload(),
            }}
          />
        </main>
      );
    }
    return this.props.children;
  }
}
