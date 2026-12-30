// FILESTAB — "Attached to this terminal": every file that was uploaded, pasted, dropped or sent here, read from the
// terminal's own `up/` folder. So it is the same for Claude Code, omp and a shell, and a reload loses nothing. The
// query is the one Browse uses for that folder; each upload and send refreshes it.

import type { ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { FsEntry } from "../../api/generated/FsEntry";
import type { TermLsAnswer } from "../../api/generated/TermLsAnswer";
import { toast } from "../../lib/toast";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { attachedFiles, shortName } from "./attachedModel";
import { displayName } from "./displayName";
import { refKind } from "./fileKinds";
import { FileName, Thumb, useFileOpen, type FileOpener, type OpenFile } from "./fileOpen";
import { absPath, downloadFile, fileHref } from "./filesApi";
import { errText, fmtBytes, PasteButton, RowList, ROWS_SHOWN, When } from "./railShared";
import { useFilesListing } from "./useFilesListing";

const NONE: readonly FsEntry[] = [];

/** The folder is made with the first file: until then it is not found. */
const isNoFolder = (e: unknown): boolean => e instanceof DriveError && e.status === 404;

/** What is attached: null when it cannot be read, "wait" while it is not known. */
export function useAttached(termId: string): readonly FsEntry[] | "wait" | null {
  const q = useFilesListing(termId, "up", "");
  if (q.isError) return isNoFolder(q.error) ? NONE : null;
  return q.data === undefined ? "wait" : attachedFiles(q.data.entries);
}

function Row({ termId, dir, e, small, opener }: { termId: string; dir: string; e: FsEntry; small: boolean; opener: FileOpener }): ReactElement {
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
  return (
    <li className="kb-filesrail__row" data-testid="attached-row">
      <div className="kb-filesrail__rowhead">
        {small ? <Thumb file={file} pictures={opener.pictures} /> : null}
        <FileName file={file} label={name} open={opener.open} />
        <span className="kb-filesrail__meta">
          {fmtBytes(e.bytes)} <When unix={e.mtime_unix} />
        </span>
      </div>
      <div className="kb-filesrail__tools">
        <PasteButton termId={termId} text={path} answer={{ path, name, kind: refKind(e.name), bytes: e.bytes }} />
      </div>
    </li>
  );
}

function List({ termId, data, opener }: { termId: string; data: TermLsAnswer; opener: FileOpener }): ReactElement {
  return (
    <>
      <RowList items={attachedFiles(data.entries)} what="attached files" row={(e, at) => <Row key={e.name} termId={termId} dir={data.dir} e={e} small={at < ROWS_SHOWN} opener={opener} />} />
      {data.truncated ? <p className="kb-filesrail__hint">The list is cut off: more files are attached than are shown.</p> : null}
    </>
  );
}

export function AttachedSection({ termId, mediaOptions }: { termId: string; mediaOptions?: MediaCacheOptions }): ReactElement {
  const q = useFilesListing(termId, "up", "");
  const opener = useFileOpen(mediaOptions);
  let body: ReactElement;
  if (q.isPending) body = <StateCard kind="loading" size="inline" title="Loading the attached files" />;
  else if (q.isError && !isNoFolder(q.error)) {
    body = <StateCard kind="degraded" size="inline" title="Could not list the attached files" reason={displayName(errText(q.error, "Request failed"))} actions={[{ label: "Retry", key: "retry", onClick: () => void q.refetch() }]} />;
  } else if (q.isError || attachedFiles(q.data.entries).length === 0) body = <StateCard kind="empty" size="inline" title="Nothing attached yet." />;
  else body = <List termId={termId} data={q.data} opener={opener} />;
  return (
    <section className="kb-filesrail__section" aria-label="Attached to this terminal" data-testid="files-attached">
      <h3 className="kb-filesrail__h">Attached to this terminal</h3>
      {body}
      {opener.layer}
    </section>
  );
}
