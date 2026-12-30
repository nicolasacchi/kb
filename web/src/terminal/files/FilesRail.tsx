// FXUI — the Files tab of the terminal's right rail (and of the phone's sheet: the same component). Lists come first,
// each with its first rows: what the session showed, what changed in the folder, what is attached to the terminal,
// what is kept in kb. Browsing the folders and saving a text are folds below them.
//
// A terminal that does not run has no runner to ask: one line stands for all that needs it, and what kb knows stays.
//
// File names, paths and server messages are DATA: every one renders as a React text node through `displayName`, never
// as HTML and never as an href. Nothing is read from terminal bytes. No xterm import.

import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useId, useRef, useState, type DragEvent, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { invalidateNow } from "../../api/eventRefresh";
import type { KbKeep } from "../../api/generated/KbKeep";
import type { KeepAnswer } from "../../api/generated/KeepAnswer";
import type { BrowseRootLabel } from "../../api/generated/BrowseRootLabel";
import type { FsEntry } from "../../api/generated/FsEntry";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { SESSION_CARD_KEY } from "../../hooks/useSessionCard";
import { toast } from "../../lib/toast";
import { DriveError } from "../phone/driveApi";
import { attachFiles, writtenSentence } from "../attach/attach";
import { takeDropped } from "../attach/useFileDrop";
import { useDraft } from "../drafts";
import { askFocus } from "../focusIntent";
import { keepsPictures } from "../harnessCaps";
import { useTermRail } from "../rail/context";
import { knowledgeKey } from "../rail/knowledge/useKnowledge";
import { SESSION_IMAGES_KEY } from "../sessionImages";
import { isOpen } from "../termRow";
import { useTerms } from "../useTerms";
import { displayName } from "./displayName";
import { AgentRecentSection } from "./AgentRecentSection";
import { AttachedSection, useAttached } from "./AttachedSection";
import { crumbsOf } from "./crumbs";
import {
  absPath,
  downloadFile,
  ERR_DENIED,
  ERR_RUNNER_TOO_OLD,
  ERR_UNKNOWN_ROOT,
  FILE_CAP_MESSAGE,
  FILE_MAX_BYTES,
  fileHref,
  isBrowseRoot,
  type FilesRoot,
} from "./filesApi";
import { FileName, useFileOpen, type OpenFile } from "./fileOpen";
import { Fold } from "./Fold";
import { keepFile, keepMessage, keepRefusal, notKept } from "./keepApi";
import { KEPT_KEY, readKeepIndexPref, writeKeepIndexPref } from "./keptApi";
import { AddTextSection } from "./AddTextSection";
import { dismissJustAttached } from "./justAttachedStore";
import { KeptSection, type KeptSectionProps } from "./KeptSection";
import { DownloadKept, errText, fmtBytes, PasteButton, RailClock, When } from "./railShared";
import { PicturesSection } from "./PicturesSection";
import { RootSwitcher, rootLabel } from "./RootSwitcher";
import { ShownSection } from "./ShownSection";
import { cancelUpload, clearUploads, removeUpload, useUploadQueue } from "./uploadRunner";
import { useFilesListing } from "./useFilesListing";
import { fullySent, type QueueItem } from "./uploadQueue";
import "./filesRail.css";

/**
 * The kb keep status of a file, shown honestly. The files corpus' kb name is
 * not on any wire the SPA reads (`KbKeep` carries the id and the stub path
 * only), so there is NO open-in-kb link: the stub path as text, a Copy action
 * and, for a stored row, the original download.
 */
function KeepStatus({ termId, name, kb }: { termId: string; name: string; kb: KbKeep }): ReactElement | null {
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
  const why = notKept(kb);
  return why === null ? null : (
    <p className={`kb-filesrail__keep${kb.status === "failed" ? " kb-filesrail__keep--bad" : ""}`} data-keep={kb.status}>
      {why}
    </p>
  );
}

function QueueRow({ termId, item, upload }: { termId: string; item: QueueItem; upload: (files: File[], index: boolean) => void }): ReactElement {
  // Sent anew and written on the prompt like any other upload. Not one that may be stored already.
  const again = item.status === "error" || (item.status === "cancelled" && !fullySent(item));
  const alone = item.status === "done" && item.result !== null ? notKept(item.result.kb) : null;
  const pct = item.total > 0 ? Math.min(100, Math.round((item.loaded / item.total) * 100)) : 0;
  return (
    <li className="kb-filesrail__row" data-testid="files-upload-row" data-status={item.status}>
      <div className="kb-filesrail__rowhead">
        <span className="kb-filesrail__name">{displayName(item.file.name)}</span>
        <span className="kb-filesrail__meta">{item.status === "done" ? "uploaded" : fmtBytes(item.file.size)}</span>
        {item.status === "queued" || item.status === "uploading" ? (
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="cancel" onClick={() => cancelUpload(termId, item.id)}>
            Cancel
          </button>
        ) : null}
        {again ? (
          <button
            type="button"
            className="kb-filesrail__btn"
            data-act="again"
            onClick={() => {
              removeUpload(termId, item.id);
              upload([item.file], item.index);
            }}
          >
            Try again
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
          {fullySent(item) ? <span data-testid="files-cancelled-maybe"> (it may still have been stored; check the attached files)</span> : null}
        </p>
      ) : null}
      {item.status === "error" ? (
        <p className="kb-filesrail__err" role="alert" data-testid="files-row-error">
          {displayName(item.error ?? "Upload failed")}
        </p>
      ) : null}
      {item.status === "done" && item.late ? (
        <p className="kb-filesrail__meta" data-testid="files-late">
          Cancelled too late: the file was stored.
        </p>
      ) : null}
      {alone !== null ? (
        <p className="kb-filesrail__keep" data-keep={item.result?.kb.status}>
          {alone}
        </p>
      ) : null}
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
    void attachFiles(termId, files, { harness, index, qc }).then(({ written }) => {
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
  // Without a place for files in kb there is nothing to keep, and so nothing to make searchable.
  const keeps = knownIdentity()?.terminal?.files !== null;
  const finished = q.items.some((i) => i.status === "done" || i.status === "error" || i.status === "cancelled");
  return (
    <section className="kb-filesrail__section" aria-labelledby={`${idxId}-h`}>
      <h3 className="kb-filesrail__h" id={`${idxId}-h`}>
        Upload files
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
      {keeps ? (
        <label className="kb-filesrail__check" htmlFor={idxId}>
          <input id={idxId} type="checkbox" checked={index} data-testid="files-index" onChange={(e) => setIndex(e.target.checked)} />
          Make the text searchable in kb
        </label>
      ) : null}
      <p className="kb-filesrail__hint">Goes on the prompt, never with Enter. Up to 32 MiB each.{keeps ? " A copy is kept in kb." : ""}</p>
      {q.items.length > 0 ? (
        <ul className="kb-filesrail__list" data-testid="files-upload-list">
          {q.items.map((i) => (
            <QueueRow key={i.id} termId={termId} item={i} upload={upload} />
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

/** The folder that holds this one; "" is the top. */
const upOf = (path: string): string => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");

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
      {path !== "" ? (
        <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="up" onClick={() => onGo(upOf(path))}>
          Up one level
        </button>
      ) : null}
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
  open,
  index,
}: {
  termId: string;
  root: FilesRoot;
  dir: string;
  path: string;
  e: FsEntry;
  onOpen: (p: string) => void;
  open: (file: OpenFile) => void;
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
      const problem = notKept(a.kb);
      setKept(a);
      if (a.kb.status === "stored") invalidateNow(qc, { queryKey: KEPT_KEY });
      if (problem !== null) toast.err(`${displayName(e.name)}: ${problem}`);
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
          <FileName file={{ name: e.name, bytes: e.bytes, href: fileHref(termId, root, rel), save: download }} open={open} />
        )}
        <span className="kb-filesrail__meta">
          {e.kind === "file" ? `${fmtBytes(e.bytes)} ` : ""}
          <When unix={e.mtime_unix} />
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

/** A remembered root, or the project folder when it is none. */
function knownRoot(held: string): FilesRoot {
  return held === "up" || /^browse:\d+$/.test(held) ? (held as FilesRoot) : "cwd";
}

function BrowseSection({ termId }: { termId: string }): ReactElement {
  // Where he was, for as long as the page is there: the tab and the phone's sheet leave it all the time.
  const [heldRoot, setRoot] = useDraft(termId, "files-browse-root");
  const [path, setPath] = useDraft(termId, "files-browse-path");
  const root = knownRoot(heldRoot);
  const [hidden, setHidden] = useState(false);
  const [keepIndex, setKeepIndex] = useState(readKeepIndexPref);
  const q = useFilesListing(termId, root, path);
  const opener = useFileOpen();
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
    const toCwd = { label: "Back to the project folder", key: "cwd", onClick: () => switchRoot("cwd") };
    if (err instanceof DriveError && err.type === ERR_DENIED) {
      body = <StateCard kind="refused" size="inline" title="Not shown: keys, .env files and git objects are never served" actions={[{ label: "Up one level", key: "up", onClick: () => setPath(upOf(path)) }]} />;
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
          <EntryRow key={`${root}:${path}:${e.name}`} termId={termId} root={root} dir={data?.dir ?? ""} path={path} e={e} onOpen={setPath} open={opener.open} index={keepIndex} />
        ))}
      </ul>
    );
  }
  return (
    <section className="kb-filesrail__section" aria-label="Browse folders">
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
        Make the text searchable when keeping (secrets are taken out, check before you rely on it)
      </label>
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
      {opener.layer}
    </section>
  );
}

/** Browse folders and Add link or text: closed until wanted, the second one open where a text waits in it. */
function Folds({ termId }: { termId: string }): ReactElement {
  const [browsing, setBrowsing] = useDraft(termId, "files-browse-open");
  const [text] = useDraft(termId, "file-text");
  const [name] = useDraft(termId, "file-name");
  const [adding, setAdding] = useState(text !== "" || name !== "");
  return (
    <>
      <Fold title="Browse folders" testId="files-fold-browse" open={browsing !== ""} onOpen={(open) => setBrowsing(open ? "1" : "")}>
        <BrowseSection termId={termId} />
      </Fold>
      <Fold title="Add link or text" testId="files-fold-addtext" open={adding} onOpen={setAdding}>
        <AddTextSection termId={termId} />
      </Fold>
    </>
  );
}

/** The kept files beside the attached ones: no file is listed twice. */
function KeptBeside(props: KeptSectionProps): ReactElement {
  return <KeptSection {...props} attached={useAttached(props.termId)} />;
}

/** Asks again for every list on the tab. One that is not on the page is not asked. */
function RefreshAll(): ReactElement {
  const { termId, sid } = useTermRail();
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const refresh = async (): Promise<void> => {
    setBusy(true);
    const keys: Array<readonly unknown[]> = [["term", "files", termId], KEPT_KEY];
    if (sid) keys.push(knowledgeKey("memories", sid), SESSION_CARD_KEY(sid), SESSION_IMAGES_KEY(sid));
    await Promise.all(keys.map((queryKey) => qc.refetchQueries({ queryKey, type: "active" })));
    setBusy(false);
  };
  return (
    <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-testid="files-refresh-all" disabled={busy} onClick={() => void refresh()}>
      Refresh
    </button>
  );
}

const NOT_RUNNING = "This terminal is not running. Its folder and uploads can be read again after it is resumed. Files kept in kb are below.";

export function FilesRail(): ReactElement {
  const { termId, harness } = useTermRail();
  // The tab was opened: the picture is in its list. One that is uploaded while it is open has its card again.
  useEffect(() => dismissJustAttached(termId), [termId]);
  const upload = useRailUpload();
  const { terms, isLoading, isError } = useTerms();
  // One that is not in the list, or a list that is not there, says nothing: it is taken as running.
  const row = terms.find((t) => t.id === termId);
  const running = row === undefined || isOpen(row);
  const known = isLoading || (isError && terms.length === 0) ? null : terms;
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
    if (!running) {
      toast.err(NOT_RUNNING);
      return;
    }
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
      <RailClock>
        <div className="kb-filesrail__top">
          <RefreshAll />
        </div>
        {running ? (
          <UploadSection termId={termId} />
        ) : (
          <p className="kb-filesrail__hint" role="status" data-testid="files-not-running">
            {NOT_RUNNING}
          </p>
        )}
        <ShownSection />
        {running ? (
          <>
            <AgentRecentSection termId={termId} />
            <AttachedSection termId={termId} />
          </>
        ) : null}
        {keepsPictures(harness) ? <PicturesSection /> : null}
        {running ? <KeptBeside termId={termId} terms={known} /> : <KeptSection termId={termId} terms={known} blocked={NOT_RUNNING} />}
        {running ? <Folds termId={termId} /> : null}
      </RailClock>
    </div>
  );
}

/** The tick "Make the text searchable in kb" is read from the DOM at drop time (one source of truth). */
function readIndex(root: Element): boolean {
  return root.querySelector<HTMLInputElement>('[data-testid="files-index"]')?.checked ?? true;
}
