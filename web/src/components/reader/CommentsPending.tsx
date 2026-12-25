import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";

/// The comments panel while its file is not here: quiet rows while it loads,
/// and when it could not be loaded, that and a way to ask again.
export default function CommentsPending({
  error,
  onRetry,
}: {
  error: string | null;
  onRetry: () => void;
}) {
  return (
    <aside className="comments-panel" aria-label="comments">
      {error ? (
        <div className="cp__pending" role="alert">
          <StateCard
            kind="degraded"
            size="inline"
            title="Couldn't load the comments"
            reason={error}
            actions={[{ label: "Try again", onClick: onRetry, key: "retry" }]}
          />
        </div>
      ) : (
        <LoadingRows rows={4} rowHeight="72px" label="Loading comments" />
      )}
    </aside>
  );
}
