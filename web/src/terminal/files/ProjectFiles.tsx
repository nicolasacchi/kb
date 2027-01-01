// "All files of the project": the folder the terminal was started in, in the large layer. The same press does the same
// thing in every project. kb-code cannot stand for it: it does not put a path on the prompt, keep a file in kb, or
// show a folder that nobody declared. Where it knows the folder there is a door to it.
//
// The hidden files and the other folders the operator opened (`[terminal.files] browse_roots`) are one small menu.
// File names, paths and server words are DATA: React text nodes through `displayName`.

import { useEffect, useRef, useState, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { BrowseRootLabel } from "../../api/generated/BrowseRootLabel";
import { useDraft } from "../drafts";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { crumbsOf } from "./crumbs";
import { displayName } from "./displayName";
import { runnerFile, useFileOpen, type OpenFile } from "./fileOpen";
import { FileRow } from "./FileRow";
import { absPath, ERR_DENIED, ERR_RUNNER_TOO_OLD, ERR_UNKNOWN_ROOT, isBrowseRoot, type FilesRoot } from "./filesApi";
import { useCodeDoor } from "./codeDoor";
import { CodeLink, useFolderFile } from "./folderFile";
import { LIST_SCROLLER, ListLayer } from "./ListLayer";
import { errText, fmtBytes, PasteButton, When } from "./railShared";
import { RootSwitcher, rootLabel } from "./RootSwitcher";
import { useFilesListing } from "./useFilesListing";

/** The folder that holds this one; "" is the top. */
const upOf = (path: string): string => (path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "");

/** A remembered root, or the project's folder when it is none. */
const knownRoot = (held: string): FilesRoot => (/^browse:\d+$/.test(held) ? (held as FilesRoot) : "cwd");

function Crumbs({ rootName, path, onGo }: { rootName: string; path: string; onGo: (p: string) => void }): ReactElement {
  return (
    <nav className="kb-filesrail__crumbs" aria-label="Folder" data-testid="files-crumbs">
      <button type="button" className="kb-filesrail__crumb" onClick={() => onGo("")}>
        {displayName(rootName)}
      </button>
      {crumbsOf(path, true).map((c) => (
        <span key={c.to} className="kb-filesrail__crumbwrap">
          <span aria-hidden="true"> / </span>
          <button type="button" className="kb-filesrail__crumb" data-collapsed={c.collapsed ? "1" : undefined} aria-label={c.collapsed ? "Show the folders in between" : undefined} onClick={() => onGo(c.to)}>
            {displayName(c.label)}
          </button>
        </span>
      ))}
      {path !== "" ? (
        <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="up" onClick={() => onGo(upOf(path))}>
          Up one level
        </button>
      ) : null}
    </nav>
  );
}

function More({ root, labels, onSwitch, hidden, onHidden }: { root: FilesRoot; labels: readonly BrowseRootLabel[]; onSwitch: (r: FilesRoot) => void; hidden: boolean; onHidden: (on: boolean) => void }): ReactElement {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    const away = (e: PointerEvent): void => {
      if (e.target instanceof Node && box.current?.contains(e.target) !== true) setOpen(false);
    };
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  return (
    <div
      className="kb-listlayer__menu"
      ref={box}
      onKeyDown={(e) => {
        if (e.key !== "Escape" || !open) return;
        e.preventDefault();
        e.stopPropagation();
        setOpen(false);
        button.current?.focus();
      }}
    >
      <button ref={button} type="button" className="kb-panel__btn" data-testid="files-more" aria-expanded={open} onClick={() => setOpen(!open)}>
        More
      </button>
      {open ? (
        <div className="kb-listlayer__drop">
          <label className="kb-filesrail__check">
            <input type="checkbox" checked={hidden} data-testid="files-hidden" onChange={(e) => onHidden(e.target.checked)} />
            Show hidden files
          </label>
          {labels.length > 0 ? <RootSwitcher root={root} labels={labels} onSwitch={onSwitch} /> : null}
        </div>
      ) : null}
    </div>
  );
}

export function ProjectFiles({ onClose, mediaOptions }: { onClose: () => void; mediaOptions?: MediaCacheOptions }): ReactElement {
  const { termId, onPasted } = useTermRail();
  const phone = onPasted !== undefined;
  // Where he was, for as long as the page is there.
  const [heldRoot, setRoot] = useDraft(termId, "files-browse-root");
  const [path, setPath] = useDraft(termId, "files-browse-path");
  const root = knownRoot(heldRoot);
  const [hidden, setHidden] = useState(false);
  const q = useFilesListing(termId, root, path);
  const opener = useFileOpen(mediaOptions, !phone, onClose);
  const fileOf = useFolderFile();
  const door = useCodeDoor(true);
  // The folder he went into takes the focus with it: the row he pressed is gone.
  const list = useRef<HTMLUListElement>(null);
  const moved = useRef(false);
  const goTo = (p: string): void => {
    moved.current = true;
    opener.close();
    setPath(p);
  };
  const switchRoot = (r: FilesRoot): void => {
    opener.close();
    setRoot(r);
    setPath("");
  };
  const { data } = q;
  useEffect(() => {
    if (!moved.current || data === undefined) return;
    moved.current = false;
    if (document.activeElement === document.body || document.activeElement?.tagName === "DIALOG") list.current?.querySelector<HTMLElement>("button")?.focus({ preventScroll: true });
  }, [data, path]);
  // The names of the other folders come with every listing: kept while another one loads or cannot be read.
  const [labels, setLabels] = useState<BrowseRootLabel[]>([]);
  useEffect(() => {
    if (data) setLabels(data.browse_roots ?? []);
  }, [data]);

  const entries = (data?.entries ?? []).filter((e) => hidden || !e.hidden);
  let body: ReactElement;
  if (q.isPending) body = <StateCard kind="loading" size="inline" title="Loading the folder" />;
  else if (q.isError) {
    const err = q.error;
    const retry = [{ label: "Try again", key: "retry", onClick: () => void q.refetch() }];
    const home = { label: "Back to the project folder", key: "cwd", onClick: () => switchRoot("cwd") };
    const typed = err instanceof DriveError ? err : null;
    if (typed?.type === ERR_DENIED) body = <StateCard kind="refused" size="inline" title="Not shown: keys, .env files and git objects are never served" actions={[{ label: "Up one level", key: "up", onClick: () => goTo(upOf(path)) }]} />;
    else if (typed?.type === ERR_UNKNOWN_ROOT) body = <StateCard kind="refused" size="inline" title="That folder is no longer configured" actions={[home]} />;
    else if (typed?.type === ERR_RUNNER_TOO_OLD) body = <StateCard kind="degraded" size="inline" title="The terminal runner is too old for other folders" reason="Update kb-termd on the host, then try again." actions={[...retry, home]} />;
    else if (typed?.status === 403) body = <StateCard kind="refused" size="inline" title="Outside the allowed folder" reason={displayName(typed.detail)} actions={retry} />;
    else if (typed?.status === 422) body = <StateCard kind="refused" size="inline" title="Not a regular file or folder" reason={displayName(typed.detail)} actions={retry} />;
    else if (typed?.status === 503) body = <StateCard kind="degraded" size="inline" title="The terminal's runner is not reachable" reason={displayName(typed.detail)} actions={retry} />;
    else body = <StateCard kind="degraded" size="inline" title="Could not read the folder" reason={displayName(errText(err, "Request failed"))} actions={retry} />;
  } else if (entries.length === 0) body = <StateCard kind="empty" size="inline" title={data && data.entries.length > 0 ? "Only hidden files here" : "This folder is empty"} />;
  else {
    const dir = data?.dir ?? "";
    const rel = (name: string): string => (path === "" ? name : `${path}/${name}`);
    // The agent cannot see another folder than the project's: nothing of it goes on the prompt or is kept.
    const other = isBrowseRoot(root);
    const rows = entries.map((e) => {
      const file: OpenFile = other ? runnerFile(termId, root, rel(e.name), { name: e.name, bytes: e.bytes }) : fileOf(rel(e.name), { name: e.name, bytes: e.bytes });
      return { e, file };
    });
    const files = rows.flatMap(({ e, file }) => (e.kind === "file" ? [file] : []));
    body = (
      <ul className="kb-rlist__rows" ref={list}>
        {rows.map(({ e, file }) => (
          <FileRow
            key={`${root}:${path}:${e.name}`}
            file={file}
            pictures={e.kind === "file" ? opener.pictures : null}
            name={e.kind === "dir" ? `${e.name}/` : e.name}
            icon={e.kind === "dir" ? "Folder" : undefined}
            scroller={LIST_SCROLLER}
            testId="files-entry"
            state={e.kind}
            current={opener.current === file.href}
            sub={
              <>
                {e.kind === "file" ? `${fmtBytes(e.bytes)} ` : ""}
                <When unix={e.mtime_unix} />
              </>
            }
            onOpen={() => (e.kind === "dir" ? goTo(rel(e.name)) : opener.open(file, files))}
          >
            {other ? null : <PasteButton termId={termId} text={absPath(dir, e.name)} icon={{ name: e.name }} onDone={onClose} />}
          </FileRow>
        ))}
      </ul>
    );
  }
  return (
    <ListLayer
      title="All files of the project"
      phone={phone}
      file={opener.layer}
      onClose={onClose}
      testId="files-project"
      head={
        <>
          {door === null || root !== "cwd" ? null : <CodeLink door={door} path={path} />}
          <button type="button" className="kb-panel__btn" data-testid="files-refresh" disabled={q.isFetching} onClick={() => void q.refetch()}>
            Refresh
          </button>
          <More root={root} labels={labels} onSwitch={switchRoot} hidden={hidden} onHidden={setHidden} />
        </>
      }
    >
      <Crumbs rootName={rootLabel(root, labels)} path={path} onGo={goTo} />
      {body}
      {data?.truncated ? (
        <p className="kb-panel__hint" data-testid="files-truncated">
          More files are here than are shown.
        </p>
      ) : null}
      {data && data.skipped > 0 ? (
        <p className="kb-panel__hint" data-testid="files-skipped">
          {data.skipped} item{data.skipped === 1 ? "" : "s"} left out (links, special files or unreadable names).
        </p>
      ) : null}
    </ListLayer>
  );
}
