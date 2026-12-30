// FILESTAB — "Attached to this terminal": every file that was uploaded, pasted, dropped or sent here, read from the
// terminal's own `up/` folder. So it is the same for Claude Code, omp and a shell, and a reload loses nothing. The
// query is the one Browse uses for that folder; each upload and send refreshes it.
//
// The newest pictures of the first rows are shown whole, across their row; the others there have a small one.

import { useEffect, useRef, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { FsEntry } from "../../api/generated/FsEntry";
import type { TermLsAnswer } from "../../api/generated/TermLsAnswer";
import { toast } from "../../lib/toast";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { attachedFiles, shortName } from "./attachedModel";
import { displayName } from "./displayName";
import { openKind, refKind } from "./fileKinds";
import { FileName, useFileOpen, type FileOpener, type OpenFile } from "./fileOpen";
import { absPath, downloadFile, fileHref } from "./filesApi";
import { attachedShown, useWantAttached } from "./justAttachedStore";
import { pictureNote, Preview, Thumb, useNear, usePicture } from "./picturePreview";
import { errText, fmtBytes, PasteButton, RowList, ROWS_SHOWN, When } from "./railShared";
import { useFilesListing } from "./useFilesListing";

const NONE: readonly FsEntry[] = [];

/** So many pictures of the first rows are shown whole. */
const WHOLE = 2;

/** How the picture of a row is shown. A row that "Show more" brought has none: nothing is loaded for it. */
type PictureSize = "whole" | "small" | "none";

/** The folder is made with the first file: until then it is not found. */
const isNoFolder = (e: unknown): boolean => e instanceof DriveError && e.status === 404;

/** What is attached: null when it cannot be read, "wait" while it is not known. */
export function useAttached(termId: string): readonly FsEntry[] | "wait" | null {
  const q = useFilesListing(termId, "up", "");
  if (q.isError) return isNoFolder(q.error) ? NONE : null;
  return q.data === undefined ? "wait" : attachedFiles(q.data.entries);
}

function Row({ termId, dir, e, size, opener }: { termId: string; dir: string; e: FsEntry; size: PictureSize; opener: FileOpener }): ReactElement {
  const name = shortName(e.name);
  const file: OpenFile = {
    fixed: true,
    name: e.name,
    shown: name,
    bytes: e.bytes,
    href: fileHref(termId, "up", e.name),
    save: () => downloadFile(termId, "up", e.name, name, { bytes: e.bytes }).catch((err: unknown) => void toast.err(`${displayName(name)}: ${errText(err, "Could not download the file.")}`)),
  };
  const path = absPath(dir, e.name);
  const row = useRef<HTMLLIElement>(null);
  const near = useNear(row, size !== "none");
  const look = usePicture(file, opener.pictures, size !== "none" && near);
  const drawn = size !== "none" && look !== null && look !== "large";
  // In the box of a whole picture the line has its place already.
  const note = look === null || size === "none" || (size === "whole" && drawn) ? null : pictureNote(look);
  return (
    <li className="kb-filesrail__row" data-testid="attached-row" ref={row}>
      {drawn && size === "whole" ? <Preview look={look} name={name} onOpen={() => opener.open(file)} /> : null}
      <div className="kb-filesrail__rowhead">
        {drawn && size === "small" ? <Thumb look={look} /> : null}
        <FileName file={file} label={name} open={opener.open} />
        <span className="kb-filesrail__meta">
          {fmtBytes(e.bytes)} <When unix={e.mtime_unix} />
        </span>
      </div>
      {note === null ? null : <p className="kb-filesrail__hint">{note}</p>}
      <div className="kb-filesrail__tools">
        <PasteButton termId={termId} text={path} answer={{ path, name, kind: refKind(e.name), bytes: e.bytes }} />
      </div>
    </li>
  );
}

function List({ termId, data, opener }: { termId: string; data: TermLsAnswer; opener: FileOpener }): ReactElement {
  const files = attachedFiles(data.entries);
  const first = files.slice(0, ROWS_SHOWN);
  const whole = first.filter((e) => openKind(e.name) === "picture").slice(0, WHOLE);
  const size = (e: FsEntry): PictureSize => (whole.includes(e) ? "whole" : first.includes(e) ? "small" : "none");
  return (
    <>
      <RowList items={files} what="attached files" row={(e) => <Row key={e.name} termId={termId} dir={data.dir} e={e} size={size(e)} opener={opener} />} />
      {data.truncated ? <p className="kb-filesrail__hint">The list is cut off: more files are attached than are shown.</p> : null}
    </>
  );
}

export function AttachedSection({ termId, mediaOptions }: { termId: string; mediaOptions?: MediaCacheOptions }): ReactElement {
  const q = useFilesListing(termId, "up", "");
  const opener = useFileOpen(mediaOptions);
  const section = useRef<HTMLElement>(null);
  // "Show in Files" of "Just attached": once there is a list to see.
  const want = useWantAttached(termId);
  const waits = q.isPending;
  useEffect(() => {
    if (want === null || waits) return;
    section.current?.scrollIntoView?.({ block: "start" });
    if (want === "focus") section.current?.querySelector<HTMLElement>("button")?.focus({ preventScroll: true });
    attachedShown(termId);
  }, [want, waits, termId]);
  let body: ReactElement;
  if (q.isPending) body = <StateCard kind="loading" size="inline" title="Loading the attached files" />;
  else if (q.isError && !isNoFolder(q.error)) {
    body = <StateCard kind="degraded" size="inline" title="Could not list the attached files" reason={displayName(errText(q.error, "Request failed"))} actions={[{ label: "Retry", key: "retry", onClick: () => void q.refetch() }]} />;
  } else if (q.isError || attachedFiles(q.data.entries).length === 0) body = <StateCard kind="empty" size="inline" title="Nothing attached yet." />;
  else body = <List termId={termId} data={q.data} opener={opener} />;
  return (
    <section className="kb-filesrail__section" aria-label="Attached to this terminal" data-testid="files-attached" ref={section}>
      <h3 className="kb-filesrail__h">Attached to this terminal</h3>
      {body}
      {opener.layer}
    </section>
  );
}
