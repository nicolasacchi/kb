// CHGDIFF — the expanded body of a Changes-tab file row: one file's diff
// against HEAD as plain text. Every line is a text node (never innerHTML);
// add/remove/hunk/meta classes use design tokens only. Fetched on demand
// (mounted only while the row is open), a manual Refresh, a designed card
// for every typed state. Nothing here persists.

import { useMemo, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { DriveError } from "../../phone/driveApi";
import { DiffLine } from "./DiffLine";
import { classifyDiff, diffStats, errorWords, stateWords, statsText } from "./diffModel";
import { useFileDiff, type ListedDiff } from "./useFileDiff";

export interface DiffBodyProps {
  /** The terminal id; empty when there is no terminal to ask. */
  termId: string;
  /** The file path, exactly as the session recorded it. */
  path: string;
  /** DOM id, referenced by the toggle's `aria-controls`. */
  id: string;
  /** The file as a list of changes has it. Absent: against the last commit, in the terminal's own folder. */
  listed?: ListedDiff;
}

export function DiffBody({ termId, path, id, listed }: DiffBodyProps): ReactElement {
  const q = useFileDiff(termId, path, true, listed);
  const text = q.data?.state === "diff" ? (q.data.diff ?? "") : "";
  const lines = useMemo(() => classifyDiff(text), [text]);
  const stats = useMemo(() => diffStats(lines), [lines]);

  let content: ReactElement;
  if (termId === "") {
    content = (
      <StateCard
        kind="empty"
        size="inline"
        title="No terminal"
        reason="Diffs are read from the terminal's working directory, and there is no terminal here."
      />
    );
  } else if (q.isPending) {
    content = <StateCard kind="loading" size="inline" title="Loading diff" />;
  } else if (q.isError && !q.data) {
    const status = q.error instanceof DriveError ? q.error.status : 0;
    const detail = q.error instanceof Error ? q.error.message : "The request failed.";
    const w = errorWords(status, detail, listed?.copy);
    content = (
      <StateCard
        kind={w.kind}
        size="inline"
        title={w.title}
        reason={w.reason}
        actions={[{ label: "Retry", key: "retry", onClick: () => void q.refetch() }]}
      />
    );
  } else if (q.data && q.data.state === "diff") {
    content = (
      <div className="kb-chgdiff__scroll" role="region" aria-label={`Diff of ${path}`} tabIndex={0}>
        <div className="kb-chgdiff__lines" data-testid="changes-diff-lines">
          {lines.map((l, i) => (
            <DiffLine key={i} kind={l.kind} text={l.text} />
          ))}
        </div>
      </div>
    );
  } else if (q.data && q.data.state !== "diff") {
    const w = stateWords(q.data.state, q.data.bytes);
    content = <StateCard kind={w.kind} size="inline" title={w.title} reason={w.reason} />;
  } else {
    content = <StateCard kind="loading" size="inline" title="Loading diff" />;
  }

  const showCounts = q.data?.state === "diff";
  return (
    <div className="kb-chgdiff" id={id} data-testid="changes-diff" data-state={q.data?.state ?? (q.isError ? "error" : "loading")}>
      <div className="kb-chgdiff__bar">
        {showCounts ? (
          <span className="kb-chgdiff__stats" data-testid="changes-diff-stats">
            {statsText(stats)}
          </span>
        ) : (
          <span />
        )}
        <button
          type="button"
          className="kb-chgrail__btn kb-chgdiff__refresh"
          data-testid="changes-diff-refresh"
          disabled={termId === "" || q.isFetching}
          onClick={() => void q.refetch()}
        >
          {q.isFetching && !q.isPending ? "Refreshing" : "Refresh"}
        </button>
      </div>
      {q.isError && q.data ? (
        <p className="kb-chgdiff__stale" role="status" data-testid="changes-diff-stale">
          Refresh failed; showing the last diff.
        </p>
      ) : null}
      {content}
    </div>
  );
}
