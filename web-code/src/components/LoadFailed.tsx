import { StateCard } from "@kb/ui/StateCard";

/// What went wrong, in words a reader can act on. `fetch` rejects with a
/// `TypeError` when nothing answered at all ("Failed to fetch"), which says
/// nothing to a reader; every other error already carries the daemon's reason.
export function loadFailedReason(error: unknown): string {
  if (error instanceof TypeError) return "The kb-code daemon did not answer. Check that it is running.";
  return error instanceof Error ? error.message : String(error);
}

export interface LoadFailedProps {
  /// What did not load, as it reads after "Couldn't load": "the boards".
  what: string;
  error: unknown;
  onRetry: () => void;
  /// An earlier answer is still on the page: one quiet line above it, so old
  /// rows are never thrown away and never pass for fresh ones.
  stale?: boolean;
  headingLevel?: 2 | 3;
}

/// The one failed-read state of the list pages: what, why, and a retry.
export default function LoadFailed({ what, error, onRetry, stale = false, headingLevel = 2 }: LoadFailedProps) {
  return (
    <StateCard
      kind="degraded"
      size={stale ? "inline" : "page"}
      title={stale ? `Couldn't refresh ${what}. This is what loaded before.` : `Couldn't load ${what}.`}
      reason={loadFailedReason(error)}
      headingLevel={headingLevel}
      actions={[{ key: "retry", label: "Try again", onClick: onRetry }]}
    />
  );
}
