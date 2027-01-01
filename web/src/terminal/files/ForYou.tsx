// "For you" of the Files tab: what the agent made to be looked at (`forYou.ts` says what that is), newest first. What
// comes while he looks waits behind one line, so no row moves under his eyes.

import { useMemo, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { currentDaemonBase } from "../../api/base";
import { artifactHref } from "../../lib/artifactHref";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { PresumedCaption } from "../BindingChip";
import type { MediaCacheOptions } from "../gfx/media";
import { useTermRail } from "../rail/context";
import { NewLine } from "../rail/shared/ListSwitch";
import type { NewRows } from "../rail/shared/seenRows";
import { ShortList } from "../rail/shared/ShortList";
import { CAPTURE_SLACK_SECS } from "../review/turnFiles";
import { useFileOpen, type OpenFile } from "./fileOpen";
import { FileRow } from "./FileRow";
import { downloadFrom } from "./filesApi";
import { useFolderFile, type FolderFileOf } from "./folderFile";
import type { FolderFile, ForYouRow, KbDocument, ToolPicture } from "./forYou";
import { errText, fmtBytes, When } from "./railShared";
import { isDraft, rowKey, type ForYouList } from "./useForYou";
import { ENDED_OPEN } from "./useRunning";

/** The door of the pictures a program keeps of its tools. */
const toolPictureHref = (sha: string): string => `${currentDaemonBase()}/api/terms/media/${encodeURIComponent(sha)}`;

const NAME_OF = "picture.png";

function pictureFile(p: ToolPicture): OpenFile {
  const href = toolPictureHref(p.sha);
  return {
    name: p.name,
    bytes: 0,
    href,
    fixed: true,
    as: "picture",
    save: () => downloadFrom(href, NAME_OF).catch((e: unknown) => void toast.err(errText(e, "Could not download the picture."))),
  };
}

function kbFile({ doc, name }: KbDocument): OpenFile {
  const href = artifactHref(doc.kb, doc.source_relative);
  return {
    name,
    bytes: 0,
    href,
    kb: { kb: doc.kb, id: doc.id },
    put: () => (
      <a className="kb-panel__btn" data-act="open-in-kb" href={href} target="_blank" rel="noreferrer noopener">
        Open in kb
      </a>
    ),
  };
}

const folderOf = (r: FolderFile, of: FolderFileOf): OpenFile => of(r.path, { name: r.path.slice(r.path.lastIndexOf("/") + 1), bytes: r.bytes, shown: r.name });

/** The files a row stands for: one, or the pictures of one turn. */
function filesOf(r: ForYouRow, of: FolderFileOf): OpenFile[] {
  if (r.kind === "kb") return [kbFile(r)];
  if (r.kind === "picture") return [pictureFile(r)];
  if (r.kind === "file") return [folderOf(r, of)];
  return r.items.map((i) => (i.kind === "file" ? folderOf(i, of) : pictureFile(i)));
}

function Sub({ r, running }: { r: ForYouRow; running: boolean }): ReactElement {
  const needsFolder = r.kind === "file" || (r.kind === "pictures" && r.items.some((i) => i.kind === "file"));
  if (needsFolder && !running) return <>{ENDED_OPEN}</>;
  const when = <When unix={r.at} />;
  if (r.kind === "kb") return <>{isDraft(r.doc) ? "Draft in kb" : "In kb"} {when}</>;
  if (r.kind === "file" && r.bytes !== null) return <>{fmtBytes(r.bytes)} {when}</>;
  return when;
}

export interface ForYouProps {
  list: ForYouList;
  shown: NewRows<ForYouRow>;
  running: boolean;
  mediaOptions?: MediaCacheOptions;
}

export function ForYou({ list, shown, running, mediaOptions }: ForYouProps): ReactElement {
  const { termId, presumed } = useTermRail();
  const now = useLiveSessions().rows.find((s) => s.term === termId);
  /** The agent has gone on since the session was saved last. */
  const behind = now !== undefined && list.captured !== null && now.since_unix > list.captured + CAPTURE_SLACK_SECS;
  const opener = useFileOpen(mediaOptions);
  const fileOf = useFolderFile(running);
  const { rows, isNew, waiting, show } = shown;
  const items = useMemo(() => rows.map((r) => ({ r, files: filesOf(r, fileOf) })), [rows, fileOf]);
  // The way to the next one leaves out what cannot be read now.
  const canOpen = (r: ForYouRow): boolean => running || r.kind === "kb" || r.kind === "picture" || (r.kind === "pictures" && r.items.every((i) => i.kind === "picture"));
  const all = items.flatMap(({ r, files }) => (canOpen(r) ? files : []));
  let body: ReactElement;
  if (rows.length > 0) {
    body = (
      <ShortList items={items} keyOf={({ r }) => rowKey(r)} testId="foryou-list">
        {({ r, files }) => (
          <FileRow
            file={files[0]}
            pictures={running || r.kind !== "file" ? opener.pictures : null}
            name={r.name}
            icon={r.kind === "pictures" ? "ImageFrame" : undefined}
            testId="foryou-row"
            state={r.kind}
            isNew={isNew(r)}
            sub={<Sub r={r} running={running} />}
            onOpen={canOpen(r) ? () => opener.open(files[0], all) : undefined}
          />
        )}
      </ShortList>
    );
  } else if (list.rows === undefined) body = <StateCard kind="loading" size="inline" title="Looking for files" />;
  else if (list.failed) body = <StateCard kind="degraded" size="inline" title="Could not read the list." actions={[{ label: "Try again", key: "retry", onClick: list.retry }]} />;
  else body = <p className="kb-rlist__empty">Nothing to see yet. What the agent wants to show you comes here.</p>;
  return (
    <div className="kb-rlist__list" data-testid="files-foryou">
      {presumed === true ? <PresumedCaption className="kb-panel__hint" /> : null}
      {rows.length > 0 ? (
        <NewLine waiting={waiting} onShow={show}>
          Newest first
        </NewLine>
      ) : null}
      {body}
      {list.failed && rows.length > 0 ? (
        <p className="kb-panel__err">
          A part of the list could not be read.{" "}
          <button type="button" className="kb-panel__btn" data-act="retry" onClick={list.retry}>
            Try again
          </button>
        </p>
      ) : null}
      {behind && list.captured !== null ? (
        <p className="kb-panel__hint" data-testid="foryou-asof">
          As of last capture, <When unix={list.captured} />.
        </p>
      ) : null}
      {opener.layer}
    </div>
  );
}

