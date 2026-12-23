// How a daemon event turns into a refetch: the burst gate and the hidden-tab
// rule, shared by the SSE bridge (queryClient.ts) and the few hooks that own
// their own event wiring (#23). No client singleton and no subscription here.

import {
  focusManager,
  type InvalidateQueryFilters,
  type Query,
  type QueryClient,
} from "@tanstack/react-query";

export const BURST_COOLDOWN_MS = 1500;

/// Leading-edge + trailing throttle, per key. The daemon's initial walk can
/// flood artifact.indexed; one invalidation per window per key is plenty, with
/// one trailing call so the last burst lands. `cooldownMs` is read after each
/// call, so a gate can wait longer while its refetch is expensive.
export function makeBurstGate(
  fire: (key: string) => void,
  cooldownMs: (key: string) => number = () => BURST_COOLDOWN_MS,
): (key: string) => void {
  const timers = new Map<string, ReturnType<typeof setTimeout>>();
  const pending = new Set<string>();
  const run = (key: string) => {
    fire(key);
    timers.set(
      key,
      setTimeout(() => {
        timers.delete(key);
        if (pending.delete(key)) run(key);
      }, cooldownMs(key)),
    );
  };
  return (key) => {
    if (timers.has(key)) pending.add(key);
    else run(key);
  };
}

/// What a HIDDEN tab still shows the operator: the blocked count in the tab
/// title and app badge, and the OS notifications (`terminal/notify`). These two
/// reads are the only source of those, and their polls pause while hidden, so
/// an event must fetch them in a hidden tab too.
function shownWhileHidden(q: Query): boolean {
  const [family, name] = q.queryKey;
  return family === "terms" || (family === "sessions" && name === "live");
}

/// Query hash -> a fetch was in flight when its event arrived. That fetch may
/// answer with data from before the event, and its success clears the library's
/// `isInvalidated` flag, so the flag alone would lose the event.
type Deferred = Map<string, boolean>;
const deferredByClient = new WeakMap<QueryClient, Deferred>();

function deferredFor(client: QueryClient): Deferred {
  const held = deferredByClient.get(client);
  if (held) return held;
  const deferred: Deferred = new Map();
  deferredByClient.set(client, deferred);
  // Runs before the library's own focus refetch (that one is async), which then
  // joins the request started here instead of sending a second one.
  const off = focusManager.subscribe((focused) => {
    if (!focused) return;
    off();
    deferredByClient.delete(client);
    void client.invalidateQueries({
      predicate: (q) => {
        const raced = deferred.get(q.queryHash);
        return raced !== undefined && (raced || q.state.isInvalidated);
      },
    });
  });
  return deferred;
}

/// Invalidate because the DAEMON said something changed (never because the
/// operator did something). In a visible tab this is `invalidateQueries`. In a
/// hidden tab the matching queries are marked stale and nothing is fetched;
/// what is mounted when the tab becomes visible again is refetched once, however
/// many events arrived. `refetchType: "none"` marks only, in both cases.
export function invalidateFromEvent(
  client: QueryClient,
  filters: InvalidateQueryFilters = {},
): void {
  if (filters.refetchType === "none" || focusManager.isFocused()) {
    void client.invalidateQueries(filters);
    return;
  }
  let shown = false;
  for (const q of client.getQueryCache().findAll(filters)) {
    if (shownWhileHidden(q)) {
      shown = true;
      continue;
    }
    const deferred = deferredFor(client);
    deferred.set(
      q.queryHash,
      deferred.get(q.queryHash) === true || q.state.fetchStatus !== "idle",
    );
  }
  void client.invalidateQueries({ ...filters, refetchType: "none" });
  if (shown) {
    void client.invalidateQueries({
      ...filters,
      predicate: (q) => shownWhileHidden(q) && (filters.predicate?.(q) ?? true),
    });
  }
}

/// The same rule for an event-driven read that does not live in the query cache:
/// `trigger` runs it now in a visible tab, or once on return in a hidden one.
/// `cancel` drops a held run (unmount).
export function makeVisibleRunner(run: () => void): {
  trigger: () => void;
  cancel: () => void;
} {
  let off: (() => void) | null = null;
  const cancel = () => {
    off?.();
    off = null;
  };
  return {
    cancel,
    trigger: () => {
      if (focusManager.isFocused()) {
        run();
        return;
      }
      off ??= focusManager.subscribe((focused) => {
        if (!focused) return;
        cancel();
        run();
      });
    },
  };
}
