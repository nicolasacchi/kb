import { LoadingRows } from "@kb/ui/LoadingRows";

/** What is known of the session a record belongs to. */
export type SessionAnswer = {
  is: "loading" | "here" | "unknown" | "failed";
  retry: () => void;
};

/// What stands in place of a session's rows while they are not there. A wait
/// and a failure are never told as "nothing was done".
export default function SessionGap({ answer }: { answer: SessionAnswer }) {
  if (answer.is === "loading") return <LoadingRows rows={3} rowHeight="32px" label="Loading the session" />;
  const failed = answer.is === "failed";
  return (
    <div className="kb-panel__tools" role={failed ? "alert" : undefined}>
      <span className={failed ? "kb-panel__err" : "kb-panel__hint"}>
        {failed ? "The session could not be loaded." : "Nothing is known of this session yet."}
      </span>
      <button type="button" className="kb-panel__btn" onClick={answer.retry}>
        Try again
      </button>
    </div>
  );
}
