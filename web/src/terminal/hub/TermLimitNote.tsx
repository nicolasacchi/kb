// MAXTERMS: the `[terminal] max_terms` limit, shown before a launch is
// refused. The numbers come from the terminal list read (`listTerms`
// publishes them next to the `["terms"]` cache; they refresh whenever that
// query refetches, so no new SSE or invalidation). Absent fields (an older
// daemon) render nothing and never disable anything.
import { useSyncExternalStore } from "react";
import { getTermsLimit, subscribeTermsLimit, type TermsLimit } from "../../api/terms";

export function useTermsLimit(): TermsLimit | null {
  return useSyncExternalStore(subscribeTermsLimit, getTermsLimit, () => null);
}

export function useAtCap(): { limit: TermsLimit | null; atCap: boolean } {
  const limit = useTermsLimit();
  return { limit, atCap: limit !== null && limit.live >= limit.max };
}

const quiet = { color: "var(--ink-mute)", fontSize: "var(--fs-sm)" } as const;

export function TermLimitNote({ variant }: { variant: "hub" | "launch" }) {
  const { limit, atCap } = useAtCap();
  if (limit === null) return null;
  const count = `${limit.live} of ${limit.max} terminals`;
  const testId = variant === "hub" ? "hub-limit" : "launch-cap-note";
  if (!atCap) {
    return (
      <span data-testid={testId} style={quiet}>
        {count}
      </span>
    );
  }
  const text =
    limit.max === 0
      ? "Terminal launching is disabled on this daemon (max_terms = 0)."
      : `${count}. Launching is paused: end one to start another.`;
  return (
    <span role="status" data-testid={testId} style={quiet}>
      {text}
    </span>
  );
}
