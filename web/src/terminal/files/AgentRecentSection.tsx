// FILERECENT — "Recent from the agent": regular files written in the
// terminal's launch working directory since the terminal started, newest
// first (the runner walks three levels, skips .git/node_modules/target and
// never follows a symlink). Rows download through the existing `downloadFile`.
// A finite-stale query with a manual Refresh (#23); the freshness caption
// ticks locally and never fetches. An older runner answers 501
// `runner-too-old`, which is a plain caption here, not an error. File names
// and paths are DATA: React text nodes through `displayName`, never HTML or
// an href. No xterm import.

import { useEffect, useState, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { FsRecentEntry } from "../../api/generated/FsRecentEntry";
import { toast } from "../../lib/toast";
import { DriveError } from "../phone/driveApi";
import { dirOf, freshness } from "./agentRecentApi";
import { displayName } from "./displayName";
import { downloadFile, ERR_RUNNER_TOO_OLD, FILE_CAP_MESSAGE, FILE_MAX_BYTES } from "./filesApi";
import { errText, fmtBytes, fmtTime } from "./railShared";
import { useAgentRecent } from "./useAgentRecent";
import "./agentRecent.css";

export const FRESH_TICK_MS = 30_000;

function RecentRow({ termId, e }: { termId: string; e: FsRecentEntry }): ReactElement {
  const [pct, setPct] = useState<number | null>(null);
  const tooBig = e.bytes > FILE_MAX_BYTES;
  const download = async (): Promise<void> => {
    setPct(0);
    try {
      await downloadFile(termId, "cwd", e.path, e.name, {
        bytes: e.bytes,
        onProgress: (l, t) => setPct(t > 0 ? Math.min(100, Math.round((l / t) * 100)) : 0),
      });
    } catch (err) {
      toast.err(`${displayName(e.name)}: ${errText(err, "Could not download the file.")}`);
    } finally {
      setPct(null);
    }
  };
  const dir = dirOf(e.path);
  return (
    <li className="kb-filesrail__row" data-testid="agent-recent-row">
      <div className="kb-filesrail__rowhead">
        <span className="kb-filesrail__name">{displayName(e.name)}</span>
        <span className="kb-filesrail__meta">
          {fmtBytes(e.bytes)} {fmtTime(e.mtime_unix)}
        </span>
      </div>
      {dir !== "" ? <span className="kb-agentrecent__dir">{displayName(dir)}/</span> : null}
      <div className="kb-filesrail__tools">
        <button
          type="button"
          className="kb-filesrail__btn"
          data-act="download"
          disabled={pct !== null}
          title={tooBig ? FILE_CAP_MESSAGE : undefined}
          onClick={() => void download()}
        >
          Download
        </button>
      </div>
      {tooBig ? <p className="kb-filesrail__hint">{FILE_CAP_MESSAGE}</p> : null}
      {pct !== null ? <progress className="kb-filesrail__bar" max={100} value={pct} aria-label="Downloading" data-testid="agent-recent-progress" /> : null}
    </li>
  );
}

export function AgentRecentSection({ termId }: { termId: string }): ReactElement {
  const q = useAgentRecent(termId);
  // A local clock for the caption only: it re-renders, it never fetches.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), FRESH_TICK_MS);
    return () => clearInterval(t);
  }, []);
  const tooOld = q.isError && q.error instanceof DriveError && q.error.type === ERR_RUNNER_TOO_OLD;
  let body: ReactElement;
  if (q.isPending) {
    body = <StateCard kind="loading" size="inline" title="Looking for files the agent wrote" />;
  } else if (tooOld) {
    body = (
      <p className="kb-filesrail__hint" role="status" data-testid="agent-recent-too-old">
        Update the host runner to see recent files
      </p>
    );
  } else if (q.isError) {
    const retry = [{ label: "Retry", key: "retry", onClick: () => void q.refetch() }];
    body = <StateCard kind="degraded" size="inline" title="Could not list recent files" reason={displayName(errText(q.error, "Request failed"))} actions={retry} />;
  } else if (q.data.entries.length === 0) {
    body = <StateCard kind="empty" size="inline" title="Nothing written since this terminal started" />;
  } else {
    body = (
      <ul className="kb-filesrail__list">
        {q.data.entries.map((e) => (
          <RecentRow key={e.path} termId={termId} e={e} />
        ))}
      </ul>
    );
  }
  return (
    <section className="kb-filesrail__section" aria-label="Recent from the agent" data-testid="files-agent-recent">
      <h3 className="kb-filesrail__h">Recent from the agent</h3>
      <div className="kb-agentrecent__head">
        <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-testid="agent-recent-refresh" disabled={q.isFetching} onClick={() => void q.refetch()}>
          Refresh
        </button>
        {q.dataUpdatedAt > 0 && !tooOld ? (
          <span className="kb-filesrail__meta" data-testid="agent-recent-fresh">
            {freshness(now - q.dataUpdatedAt)}
          </span>
        ) : null}
      </div>
      {q.data?.truncated ? (
        <p className="kb-filesrail__hint" data-testid="agent-recent-truncated">
          The list is cut off: more files exist than are shown.
        </p>
      ) : null}
      {body}
    </section>
  );
}
