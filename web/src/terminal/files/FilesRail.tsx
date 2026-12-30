// FXUI — the Files tab of the terminal's right rail: Upload (queue, progress,
// cancel), Browse (the working tree and the uploads over `ls`), Download and
// Recent (this browser session's uploads). Desktop-first; single column so it
// also sits in the phone sheet. File names, paths and server messages are DATA:
// every one renders as a React text node through `displayName`, never as HTML
// and never as an href. Nothing is read from terminal bytes. No xterm import.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useId, useRef, useState, type DragEvent, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { invalidateNow } from "../../api/eventRefresh";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { KbKeep } from "../../api/generated/KbKeep";
import type { KeepAnswer } from "../../api/generated/KeepAnswer";
import type { BrowseRootLabel } from "../../api/generated/BrowseRootLabel";
import type { FsEntry } from "../../api/generated/FsEntry";
import { toast } from "../../lib/toast";
import { DriveError } from "../phone/driveApi";
import { attachFiles, writtenSentence } from "../attach/attach";
import { takeDropped } from "../attach/useFileDrop";
import { askFocus } from "../focusIntent";
import { useTermRail } from "../rail/context";
import { displayName } from "./displayName";
import { AgentRecentSection } from "./AgentRecentSection";
import { crumbsOf } from "./crumbs";
import {
  absPath,
  downloadFile,
  ERR_DENIED,
  ERR_RUNNER_TOO_OLD,
  ERR_UNKNOWN_ROOT,
  FILE_CAP_MESSAGE,
  FILE_MAX_BYTES,
  isBrowseRoot,
  type FilesRoot,
} from "./filesApi";
import { keepAnswerProblem, keepFile, keepMessage, keepRefusal } from "./keepApi";
import { KEPT_KEY, readKeepIndexPref, writeKeepIndexPref } from "./keptApi";
import { AddTextSection } from "./AddTextSection";
import { KeptSection } from "./KeptSection";
import { DownloadKept, errText, fmtBytes, fmtTime, PasteButton } from "./railShared";
import { PicturesSection } from "./PicturesSection";
import { useRecent } from "./recentStore";
import { RootSwitcher, rootLabel } from "./RootSwitcher";
import { cancelUpload, clearUploads, useUploadQueue } from "./uploadRunner";
import { useFilesListing } from "./useFilesListing";
import { fullySent, type QueueItem } from "./uploadQueue";
import "./filesRail.css";

/**
 * The kb keep status of a file, shown honestly. The files corpus' kb name is
 * not on any wire the SPA reads (`KbKeep` carries the id and the stub path
 * only), so there is NO open-in-kb link: the stub path as text, a Copy action
 * and, for a stored row, the original download.
 */
function KeepStatus({ termId, name, kb }: { termId: string; name: string; kb: KbKeep }): ReactElement {
  const copy = (): void => {
    if (kb.stub_rel && navigator.clipboard) void navigator.clipboard.writeText(kb.stub_rel).catch(() => {});
  };
  if (kb.status === "stored") {
    return (
      <div className="kb-filesrail__keep" data-keep="stored">
        <p className="kb-filesrail__keep-line">
          {kb.created === false ? "Already kept in kb" : "Kept in kb"}
          {kb.inlined ? " (content indexed)" : ""}
          {kb.stub_rel ? <>: <code className="kb-filesrail__path">{displayName(kb.stub_rel)}</code></> : null}
        </p>
        <div className="kb-filesrail__tools">
          {kb.stub_rel ? (
            <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="copy-stub" onClick={copy}>
              Copy
            </button>
          ) : null}
          {kb.id ? <DownloadKept termId={termId} id={kb.id} name={name} /> : null}
        </div>
      </div>
    );
  }
  const why = kb.reason ? `: ${displayName(kb.reason)}` : "";
  return (
    <p className={`kb-filesrail__keep${kb.status === "failed" ? " kb-filesrail__keep--bad" : ""}`} data-keep={kb.status}>
      {kb.status === "skipped" ? "Not kept in kb" : kb.status === "failed" ? "kb keep failed" : displayName(kb.status)}
      {why}
    </p>
  );
}

function ResultBlock({ termId, r, late = false }: { termId: string; r: FileUploadAnswer; late?: boolean }): ReactElement {
  return (
    <div className="kb-filesrail__result">
      {late ? (
        <p className="kb-filesrail__meta" data-testid="files-late">
          Cancelled too late: the file was stored.
        </p>
      ) : null}
      <code className="kb-filesrail__path" data-testid="files-runner-path">
        {displayName(r.path)}
      </code>
      <PasteButton termId={termId} text={r.path} answer={r} />
      <KeepStatus termId={termId} name={r.name} kb={r.kb} />
    </div>
  );
}

function QueueRow({ termId, item }: { termId: string; item: QueueItem }): ReactElement {
  const pct = item.total > 0 ? Math.min(100, Math.round((item.loaded / item.total) * 100)) : 0;
  return (
    <li className="kb-filesrail__row" data-testid="files-upload-row" data-status={item.status}>
      <div className="kb-filesrail__rowhead">
        <span className="kb-filesrail__name">{displayName(item.file.name)}</span>
        <span className="kb-filesrail__meta">{fmtBytes(item.file.size)}</span>
        {item.status === "queued" || item.status === "uploading" ? (
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="cancel" onClick={() => cancelUpload(termId, item.id)}>
            Cancel
          </button>
        ) : null}
      </div>
      {item.status === "queued" ? <p className="kb-filesrail__meta">Waiting</p> : null}
      {item.status === "uploading" ? (
        <progress className="kb-filesrail__bar" max={100} value={pct} aria-label={`Uploading ${displayName(item.file.name)}`} data-testid="files-progress">
          {pct}%
        </progress>
      ) : null}
      {item.status === "cancelled" ? (
        <p className="kb-filesrail__meta" data-testid="files-cancelled">
          cancelled
          {fullySent(item) ? <span data-testid="files-cancelled-maybe"> (it may still have been stored; check Uploads)</span> : null}
        </p>
      ) : null}
      {item.status === "error" ? (
        <p className="kb-filesrail__err" role="alert" data-testid="files-row-error">
          {displayName(item.error ?? "Upload failed")}
        </p>
      ) : null}
      {item.status === "done" && item.result ? <ResultBlock termId={termId} r={item.result} late={item.late} /> : null}
    </li>
  );
}

/** Upload files from this tab: they are written on the terminal's prompt, and what they are is kept in kb. */
function useRailUpload(): (files: File[], index: boolean) => void {
  const qc = useQueryClient();
  const { termId, harness, onPasted } = useTermRail();
  return (files, index) => {
    // The computer: the keyboard goes to the prompt at once. The phone has its sheet over the terminal until then.
    if (onPasted === undefined) askFocus(termId);
    void attachFiles(termId, files, { harness, index, keepPictures: true, qc }).then(({ written }) => {
      if (written.length === 0) return;
      toast.ok(writtenSentence(harness, written));
      onPasted?.();
    });
  };
}

function UploadSection({ termId }: { termId: string }): ReactElement {
  const upload = useRailUpload();
  const q = useUploadQueue(termId);
  const [index, setIndex] = useState(true);
  const input = useRef<HTMLInputElement | null>(null);
  const idxId = useId();
  const finished = q.items.some((i) => i.status === "done" || i.status === "error" || i.status === "cancelled");
  return (
    <section className="kb-filesrail__section" aria-labelledby={`${idxId}-h`}>
      <h3 className="kb-filesrail__h" id={`${idxId}-h`}>
        Upload
      </h3>
      <div className="kb-filesrail__tools">
        <button type="button" className="kb-filesrail__btn" data-testid="files-upload-btn" onClick={() => input.current?.click()}>
          Upload files
        </button>
        <input
          ref={input}
          type="file"
          multiple
          hidden
          data-testid="files-input"
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            e.target.value = "";
            if (files.length > 0) upload(files, index);
          }}
        />
        {finished ? (
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="clear" onClick={() => clearUploads(termId)}>
            Clear
          </button>
        ) : null}
      </div>
      <label className="kb-filesrail__check" htmlFor={idxId}>
        <input id={idxId} type="checkbox" checked={index} data-testid="files-index" onChange={(e) => setIndex(e.target.checked)} />
        Index content in kb
      </label>
      <p className="kb-filesrail__hint">Each file is also written on the terminal's prompt. Enter is never pressed.</p>
      <p className="kb-filesrail__hint">Text-like uploads are indexed so they are searchable in kb, unless you untick this. Session files may contain unscrubbed content.</p>
      <p className="kb-filesrail__hint">On a phone the chooser decides the sources (camera, gallery or files). On a desktop you can also drop files anywhere on this tab. Up to 32 MiB each.</p>
      {q.items.length > 0 ? (
        <ul className="kb-filesrail__list" data-testid="files-upload-list">
          {q.items.map((i) => (
            <QueueRow key={i.id} termId={termId} item={i} />
          ))}
        </ul>
      ) : null}
    </section>
  );
}

const NARROW_QUERY = "(max-width: 480px)";

/** Narrow screens fold the middle of the path (root + last two stay); follows a rotation live. */
function useNarrow(): boolean {
  const mq = (): MediaQueryList | null =>
    typeof window !== "undefined" && typeof window.matchMedia === "function" ? window.matchMedia(NARROW_QUERY) : null;
  const [narrow, setNarrow] = useState<boolean>(() => mq()?.matches ?? false);
  useEffect(() => {
    const m = mq();
    if (!m) return;
    const f = (): void => setNarrow(m.matches);
    f();
    m.addEventListener("change", f);
    return () => m.removeEventListener("change", f);
  }, []);
  return narrow;
}

function Crumbs({ rootName, path, onGo }: { rootName: string; path: string; onGo: (p: string) => void }): ReactElement {
  const narrow = useNarrow();
  const crumbs = crumbsOf(path, narrow);
  return (
    <nav className="kb-filesrail__crumbs" aria-label="Directory path" data-testid="files-crumbs">
      <button type="button" className="kb-filesrail__crumb" onClick={() => onGo("")}>
        {displayName(rootName)}
      </button>
      {crumbs.map((c) => (
        <span key={c.to} className="kb-filesrail__crumbwrap">
          <span aria-hidden="true"> / </span>
          <button
            type="button"
            className="kb-filesrail__crumb"
            data-collapsed={c.collapsed ? "1" : undefined}
            aria-label={c.collapsed ? "Show the folders in between" : undefined}
            onClick={() => onGo(c.to)}
          >
            {displayName(c.label)}
          </button>
        </span>
      ))}
    </nav>
  );
}

function EntryRow({
  termId,
  root,
  dir,
  path,
  e,
  onOpen,
  index,
}: {
  termId: string;
  root: FilesRoot;
  dir: string;
  path: string;
  e: FsEntry;
  onOpen: (p: string) => void;
  index: boolean;
}): ReactElement {
  const [pct, setPct] = useState<number | null>(null);
  const [keeping, setKeeping] = useState(false);
  const [kept, setKept] = useState<KeepAnswer | null>(null);
  const [keepErr, setKeepErr] = useState<string | null>(null);
  const qc = useQueryClient();
  const rel = path === "" ? e.name : `${path}/${e.name}`;
  const download = async (): Promise<void> => {
    setPct(0);
    try {
      await downloadFile(termId, root, rel, e.name, {
        bytes: e.bytes,
        onProgress: (l, t) => setPct(t > 0 ? Math.min(100, Math.round((l / t) * 100)) : 0),
      });
    } catch (err) {
      toast.err(`${displayName(e.name)}: ${errText(err, "Could not download the file.")}`);
    } finally {
      setPct(null);
    }
  };
  // An extra browse root is download-only: Keep reads the working tree or the
  // uploads, and a pasted path would be relative to a root the agent cannot see.
  const extra = isBrowseRoot(root);
  const keep = async (): Promise<void> => {
    if (root !== "cwd" && root !== "up") return;
    const refusal = keepRefusal(e);
    const fail = (msg: string): void => {
      setKeepErr(msg);
      toast.err(`${displayName(e.name)}: ${msg}`);
    };
    setKept(null);
    setKeepErr(null);
    if (refusal !== null) {
      fail(refusal);
      return;
    }
    setKeeping(true);
    try {
      const a = await keepFile(termId, { root, path: rel, index });
      const problem = keepAnswerProblem(a);
      setKept(a);
      if (a.kb.status === "stored") invalidateNow(qc, { queryKey: KEPT_KEY });
      if (problem !== null) toast.err(`${displayName(e.name)}: ${displayName(problem)}`);
    } catch (err) {
      fail(keepMessage(err));
    } finally {
      setKeeping(false);
    }
  };
  const tooBig = e.kind === "file" && e.bytes > FILE_MAX_BYTES;
  return (
    <li className="kb-filesrail__row" data-testid="files-entry" data-kind={e.kind}>
      <div className="kb-filesrail__rowhead">
        {e.kind === "dir" ? (
          <button type="button" className="kb-filesrail__link" data-act="open" onClick={() => onOpen(rel)}>
            {displayName(e.name)}/
          </button>
        ) : (
          <span className="kb-filesrail__name">{displayName(e.name)}</span>
        )}
        <span className="kb-filesrail__meta">
          {e.kind === "file" ? `${fmtBytes(e.bytes)} ` : ""}
          {fmtTime(e.mtime_unix)}
        </span>
      </div>
      <div className="kb-filesrail__tools">
        {e.kind === "file" ? (
          <button type="button" className="kb-filesrail__btn" data-act="download" disabled={pct !== null} title={tooBig ? FILE_CAP_MESSAGE : undefined} onClick={() => void download()}>
            Download
          </button>
        ) : null}
        {extra ? null : <PasteButton termId={termId} text={absPath(dir, e.name)} />}
        {e.kind === "file" && !extra ? (
          <button type="button" className="kb-filesrail__btn" data-act="keep" disabled={keeping} onClick={() => void keep()}>
            Keep in kb
          </button>
        ) : null}
      </div>
      {keepErr !== null ? (
        <p className="kb-filesrail__err" role="alert" data-testid="files-keep-error">
          {displayName(keepErr)}
        </p>
      ) : null}
      {kept !== null ? (
        <div className="kb-filesrail__result" data-testid="files-keep-result">
          <p className="kb-filesrail__meta">
            {displayName(kept.name)} · {fmtBytes(kept.bytes)}
          </p>
          <KeepStatus termId={termId} name={kept.name} kb={kept.kb} />
        </div>
      ) : null}
      {tooBig ? <p className="kb-filesrail__hint">{FILE_CAP_MESSAGE}</p> : null}
      {pct !== null ? <progress className="kb-filesrail__bar" max={100} value={pct} aria-label="Downloading" data-testid="files-dl-progress" /> : null}
    </li>
  );
}

function BrowseSection({ termId }: { termId: string }): ReactElement {
  const [root, setRoot] = useState<FilesRoot>("cwd");
  const [path, setPath] = useState("");
  const [hidden, setHidden] = useState(false);
  const [keepIndex, setKeepIndex] = useState(readKeepIndexPref);
  const q = useFilesListing(termId, root, path);
  const switchRoot = (r: FilesRoot): void => {
    setRoot(r);
    setPath("");
  };
  // The root labels ride every listing answer; remember the latest so the
  // switcher stays put while another root loads or answers an error.
  const [labels, setLabels] = useState<BrowseRootLabel[]>([]);
  const seen = q.data?.browse_roots;
  useEffect(() => {
    if (q.data) setLabels(seen ?? []);
  }, [q.data, seen]);
  const data = q.data;
  const entries = (data?.entries ?? []).filter((e) => hidden || !e.hidden);
  let body: ReactElement;
  if (q.isPending) {
    body = <StateCard kind="loading" size="inline" title="Loading the directory" />;
  } else if (q.isError) {
    const err = q.error;
    const retry = [{ label: "Retry", key: "retry", onClick: () => void q.refetch() }];
    const toCwd = { label: "Back to the working tree", key: "cwd", onClick: () => switchRoot("cwd") };
    if (err instanceof DriveError && err.type === ERR_DENIED) {
      body = <StateCard kind="refused" size="inline" title="Not shown: keys, .env files and git objects are never served" actions={[{ label: "Up one level", key: "up", onClick: () => setPath(path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "") }]} />;
    } else if (err instanceof DriveError && err.type === ERR_UNKNOWN_ROOT) {
      body = <StateCard kind="refused" size="inline" title="That location is no longer configured" actions={[toCwd]} />;
    } else if (err instanceof DriveError && err.type === ERR_RUNNER_TOO_OLD) {
      body = <StateCard kind="degraded" size="inline" title="The terminal runner is too old for extra locations" reason="Update kb-termd on the host, then retry." actions={[...retry, toCwd]} />;
    } else if (err instanceof DriveError && err.status === 403) {
      body = <StateCard kind="refused" size="inline" title="Outside the allowed folder" reason={displayName(err.detail)} actions={retry} />;
    } else if (err instanceof DriveError && err.status === 422) {
      body = <StateCard kind="refused" size="inline" title="Not a regular file or folder" reason={displayName(err.detail)} actions={retry} />;
    } else if (err instanceof DriveError && err.status === 503) {
      body = <StateCard kind="degraded" size="inline" title="The terminal's runner is not reachable" reason={displayName(err.detail)} actions={retry} />;
    } else {
      body = <StateCard kind="degraded" size="inline" title="Could not list the directory" reason={displayName(errText(err, "Request failed"))} actions={retry} />;
    }
  } else if (entries.length === 0) {
    body = <StateCard kind="empty" size="inline" title={data && data.entries.length > 0 ? "Only hidden files here" : "This folder is empty"} />;
  } else {
    body = (
      <ul className="kb-filesrail__list">
        {entries.map((e) => (
          <EntryRow key={`${root}:${path}:${e.name}`} termId={termId} root={root} dir={data?.dir ?? ""} path={path} e={e} onOpen={setPath} index={keepIndex} />
        ))}
      </ul>
    );
  }
  return (
    <section className="kb-filesrail__section" aria-label="Browse">
      <h3 className="kb-filesrail__h">Browse</h3>
      <RootSwitcher root={root} labels={labels} onSwitch={switchRoot}>
        <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-testid="files-refresh" disabled={q.isFetching} onClick={() => void q.refetch()}>
          Refresh
        </button>
      </RootSwitcher>
      <label className="kb-filesrail__check">
        <input type="checkbox" checked={hidden} data-testid="files-hidden" onChange={(e) => setHidden(e.target.checked)} />
        Show hidden files
      </label>
      <label className="kb-filesrail__check">
        <input
          type="checkbox"
          checked={keepIndex}
          data-testid="files-keep-index"
          onChange={(e) => {
            setKeepIndex(e.target.checked);
            writeKeepIndexPref(e.target.checked);
          }}
        />
        Index content when keeping in kb
      </label>
      <p className="kb-filesrail__hint">Keep in kb stores a copy and a stub page. With indexing on, secrets are scrubbed from the text but check it before you rely on that.</p>
      <Crumbs rootName={rootLabel(root, labels)} path={path} onGo={setPath} />
      {data?.truncated ? (
        <p className="kb-filesrail__hint" data-testid="files-truncated">
          The list is cut off: more entries exist than are shown.
        </p>
      ) : null}
      {data && data.skipped > 0 ? (
        <p className="kb-filesrail__hint" data-testid="files-skipped">
          {data.skipped} item{data.skipped === 1 ? "" : "s"} left out (links, special files or unreadable names).
        </p>
      ) : null}
      {body}
    </section>
  );
}

function RecentSection({ termId }: { termId: string }): ReactElement | null {
  const recent = useRecent(termId);
  if (recent.length === 0) return null;
  return (
    <section className="kb-filesrail__section" aria-label="Recent uploads">
      <h3 className="kb-filesrail__h">Recent</h3>
      <p className="kb-filesrail__hint">Uploads from this browser session only.</p>
      <ul className="kb-filesrail__list">
        {recent.map((r, i) => (
          <li key={`${i}:${r.sha256}:${r.path}`} className="kb-filesrail__row" data-testid="files-recent-row">
            <span className="kb-filesrail__name">{displayName(r.name)}</span>
            <ResultBlock termId={termId} r={r} />
          </li>
        ))}
      </ul>
    </section>
  );
}

export function FilesRail(): ReactElement {
  const { termId } = useTermRail();
  const upload = useRailUpload();
  const [over, setOver] = useState(false);
  const hasFiles = (e: DragEvent): boolean => Array.from(e.dataTransfer?.types ?? []).includes("Files");
  const onDragOver = useCallback((e: DragEvent) => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    setOver(true);
  }, []);
  const onDrop = (e: DragEvent): void => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    setOver(false);
    const files = takeDropped(e.dataTransfer);
    if (files.length > 0) upload(files, readIndex(e.currentTarget));
  };
  return (
    <div
      className="kb-filesrail"
      data-testid="files-rail"
      data-dragover={over ? "1" : "0"}
      onDragOver={onDragOver}
      onDragLeave={() => setOver(false)}
      onDrop={onDrop}
    >
      <UploadSection termId={termId} />
      <AddTextSection termId={termId} />
      <KeptSection termId={termId} />
      <PicturesSection />
      <BrowseSection termId={termId} />
      <AgentRecentSection termId={termId} />
      <RecentSection termId={termId} />
    </div>
  );
}

/** The "Index content in kb" tickbox is read from the DOM at drop time (one source of truth). */
function readIndex(root: Element): boolean {
  return root.querySelector<HTMLInputElement>('[data-testid="files-index"]')?.checked ?? true;
}
