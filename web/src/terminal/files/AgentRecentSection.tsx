// FILERECENT — "Changed in this folder": regular files written in the
// terminal's launch working directory since the terminal started, newest
// first (the runner walks three levels, skips .git/node_modules/target and
// never follows a symlink). It goes by the time of a file alone, so a git pull
// or another agent is in it too. The name opens a row (`fileOpen.tsx`).
// A finite-stale query and the tab's Refresh (#23); the freshness caption
// ticks locally and never fetches. An older runner answers 501
// `runner-too-old`, which is a plain caption here, not an error. File names
// and paths are DATA: React text nodes through `displayName`, never HTML or
// an href. No xterm import.

import { useEffect, useState, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { FsRecentEntry } from "../../api/generated/FsRecentEntry";
import { toast } from "../../lib/toast";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { dirOf, freshness } from "./agentRecentApi";
import { displayName } from "./displayName";
import { FileName, useFileOpen, type OpenFile } from "./fileOpen";
import { absPath, downloadFile, ERR_RUNNER_TOO_OLD, FILE_CAP_MESSAGE, FILE_MAX_BYTES, fileHref } from "./filesApi";
import { errText, fmtBytes, PasteButton, RowList, When } from "./railShared";
import { useAgentRecent } from "./useAgentRecent";
import "./agentRecent.css";

export const FRESH_TICK_MS = 30_000;

function RecentRow({ termId, cwd, e, open }: { termId: string; cwd?: string; e: FsRecentEntry; open: (file: OpenFile) => void }): ReactElement {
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
  const file: OpenFile = { name: e.name, bytes: e.bytes, href: fileHref(termId, "cwd", e.path), save: download };
  return (
    <li className="kb-filesrail__row" data-testid="agent-recent-row">
      <div className="kb-filesrail__rowhead">
        <FileName file={file} open={open} />
        <span className="kb-filesrail__meta">
          {fmtBytes(e.bytes)} <When unix={e.mtime_unix} />
        </span>
      </div>
      {dir !== "" ? <span className="kb-agentrecent__dir">{displayName(dir)}/</span> : null}
      <div className="kb-filesrail__tools">
        {cwd ? <PasteButton termId={termId} text={absPath(cwd, e.path)} /> : null}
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

export function AgentRecentSection({ termId, mediaOptions }: { termId: string; mediaOptions?: MediaCacheOptions }): ReactElement {
  const q = useAgentRecent(termId);
  const { cwd, selectTab } = useTermRail();
  const opener = useFileOpen(mediaOptions);
  // A local clock for the caption only: it re-renders, it never fetches.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), FRESH_TICK_MS);
    return () => clearInterval(t);
  }, []);
  const tooOld = q.isError && q.error instanceof DriveError && q.error.type === ERR_RUNNER_TOO_OLD;
  let body: ReactElement;
  if (q.isPending) {
    body = <StateCard kind="loading" size="inline" title="Looking for changed files" />;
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
    body = <StateCard kind="empty" size="inline" title="No changed files in the first three folder levels" />;
  } else {
    body = (
      <RowList items={q.data.entries} what="changed files" row={(e) => <RecentRow key={e.path} termId={termId} cwd={cwd} e={e} open={opener.open} />} />
    );
  }
  return (
    <section className="kb-filesrail__section" aria-label="Changed in this folder" data-testid="files-agent-recent">
      <h3 className="kb-filesrail__h">Changed in this folder</h3>
      <p className="kb-filesrail__hint">
        Since this terminal was last started, up to three folders deep.{" "}
        {q.dataUpdatedAt > 0 && !tooOld ? <span data-testid="agent-recent-fresh">{freshness(now - q.dataUpdatedAt)}</span> : null}
      </p>
      {q.data?.truncated ? (
        <p className="kb-filesrail__hint" data-testid="agent-recent-truncated">
          The list is cut off: more files exist than are shown.
        </p>
      ) : null}
      {body}
      {selectTab !== undefined ? (
        <div className="kb-filesrail__tools">
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="to-changes" onClick={() => selectTab("changes")}>
            Edited files are also in Changes
          </button>
        </div>
      ) : null}
      {opener.layer}
    </section>
  );
}
