// "You sent" of the Files tab: one row for each file he gave this terminal, from the moment it is added
// (`sentModel.ts`), and Add above them. The same for Claude Code, omp and a shell; a reload loses nothing.
//
// A terminal that has ended has no runner to ask for its folder: the copies kb made of its files stand here then.

import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import type { FsEntry } from "../../api/generated/FsEntry";
import type { KeptFile } from "../../api/generated/KeptFile";
import { artifactHref } from "../../lib/artifactHref";
import { toast } from "../../lib/toast";
import type { WrittenFile } from "../attach/attach";
import { useDraft } from "../drafts";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { ShortList } from "../rail/shared/ShortList";
import { AddMenu, type Adding } from "./AddMenu";
import { DeleteSent } from "./DeleteSent";
import { displayName } from "./displayName";
import { refKind } from "./fileKinds";
import { runnerFile, useFileOpen, type OpenFile } from "./fileOpen";
import { FileRow } from "./FileRow";
import { absPath, downloadKept, keptHref } from "./filesApi";
import { attachedShown, useWantAttached } from "./justAttachedStore";
import { fetchKeptPage, KEPT_STALE_MS, keptOfKey } from "./keptApi";
import { useOffPrompt } from "./offPrompt";
import { errText, fmtBytes, PasteButton, When } from "./railShared";
import { batchOf, batchSpan, sentRows, type Batch, type SentRow, type Span } from "./sentModel";
import { useFilesListing } from "./useFilesListing";
import { keepsFiles, useRailAgain } from "./useRailUpload";
import { ENDED_ADD, ENDED_PROMPT } from "./useRunning";
import { cancelUpload, cancelUploads, removeUpload, useUploadQueue } from "./uploadRunner";
import type { QueueItem } from "./uploadQueue";

/** Over so many rows there is a field to find one by its name. */
const FIND_OVER = 10;
const NONE: readonly FsEntry[] = [];
const NO_KEPT: readonly KeptFile[] = [];

/** The folder is made with the first file: until then it is not found. */
const isNoFolder = (e: unknown): boolean => e instanceof DriveError && e.status === 404;

export interface SentList {
  rows: SentRow[];
  /** The number on the switch; undefined while it is not known. */
  total: number | undefined;
  loading: boolean;
  failed: boolean;
  retry: () => void;
  /** The folder the files are in. */
  dir: string;
  /** The corpus of the kept ones. */
  kb: string;
  truncated: boolean;
  /** The line for many files that are sent at once; it stays until he leaves the tab. */
  batch: Batch | null;
}

/** Called where the tab lives: the number on the switch and the line for many outlive the list. */
export function useSent(termId: string, running: boolean): SentList {
  const { items: queue } = useUploadQueue(termId);
  const up = useFilesListing(termId, "up", "", running);
  const keeps = keepsFiles();
  const kept = useQuery({
    queryKey: keptOfKey(termId),
    queryFn: ({ signal }) => fetchKeptPage(null, signal, termId),
    enabled: !running && keeps && termId !== "",
    staleTime: KEPT_STALE_MS,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const [was, setSpan] = useState<Span | null>(null);
  const span = useMemo(() => batchSpan(queue, was), [queue, was]);
  useEffect(() => setSpan(span), [span]);

  const none = up.isError && isNoFolder(up.error);
  const folder = running ? (up.data?.entries ?? (none ? NONE : null)) : null;
  const copies = running ? NO_KEPT : (kept.data?.items ?? NO_KEPT);
  const rows = useMemo(() => sentRows({ queue, folder, kept: copies }), [queue, folder, copies]);
  const loading = running ? up.isPending : keeps && kept.isPending;
  const failed = running ? up.isError && !none && up.data === undefined : kept.isError && kept.data === undefined;
  return {
    rows,
    total: loading || failed ? undefined : rows.length,
    loading,
    failed,
    retry: () => void (running ? up.refetch() : kept.refetch()),
    dir: up.data?.dir ?? "",
    kb: kept.data?.kb ?? "",
    truncated: running ? up.data?.truncated === true : kept.data?.next_cursor != null,
    batch: batchOf(queue, span),
  };
}

/** How it is written on the prompt: once more, in the form the program reads. */
function answerOf(dir: string, r: SentRow): WrittenFile | undefined {
  if (r.item?.result) return r.item.result;
  return r.stored === null || dir === "" ? undefined : { path: absPath(dir, r.stored), name: r.name, kind: refKind(r.stored), bytes: r.bytes };
}

const PLAIN: Pick<OpenFile, "fixed"> = { fixed: true };

/** What opens; null while there is nothing to open. */
function openFileOf(termId: string, running: boolean, r: SentRow, answer: WrittenFile | undefined, kb: string): OpenFile | null {
  const { kept, stored } = r;
  if (kept !== null) {
    return {
      ...PLAIN,
      name: r.name,
      bytes: r.bytes,
      href: keptHref(termId, kept.id),
      save: () => downloadKept(termId, kept.id, r.name).catch((e: unknown) => void toast.err(`${displayName(r.name)}: ${errText(e, "Could not download the file.")}`)),
      more: kb === "" || kept.stub_rel === "" ? undefined : () => <PageInKb kb={kb} rel={kept.stub_rel} />,
    };
  }
  // A terminal that has ended has no runner to read its folder.
  if (stored === null || !running) return null;
  const file = runnerFile(termId, "up", stored, { name: stored, shown: r.name, bytes: r.bytes });
  return {
    ...file,
    ...PLAIN,
    put: (done) => (
      <>
        {answer === undefined ? null : <PasteButton key={`put ${stored}`} termId={termId} text={answer.path} answer={answer} onDone={done} />}
        <DeleteSent key={`bin ${stored}`} termId={termId} stored={stored} open={{ href: file.href, close: done }} />
      </>
    ),
  };
}

export function PageInKb({ kb, rel }: { kb: string; rel: string }): ReactElement {
  return (
    <a className="kb-panel__btn" data-act="kept-open" href={artifactHref(kb, rel)} target="_blank" rel="noreferrer noopener">
      Page in kb
    </a>
  );
}

function Line({ r, off }: { r: SentRow; off: boolean }): ReactElement {
  const name = displayName(r.name);
  if (r.state === "waiting") return <>Waiting</>;
  if (r.state === "sending") {
    return (
      <>
        <progress className="kb-filesrail__bar kb-filesrail__bar--row" max={100} value={r.pct} aria-label={`Sending ${name}`} data-testid="files-progress" /> {r.pct}%
      </>
    );
  }
  if (r.state === "failed") return <>Not sent: {displayName(r.why ?? "the upload failed")}</>;
  if (r.state === "cancelled") return <>Cancelled{r.why === null ? "" : `. ${r.why}`}</>;
  if (off) return <>Not on the prompt yet</>;
  if (r.late) return <>Sent before you cancelled</>;
  if (r.why !== null) return <>Sent. {r.why}</>;
  return (
    <>
      {fmtBytes(r.bytes)} <When unix={r.at} />
    </>
  );
}

function Act({ act, label, title, onPress, children }: { act: string; label: string; title: string; onPress: () => void; children: ReactNode }): ReactElement {
  return (
    <button type="button" className="kb-rlist__act" data-act={act} aria-label={label} title={title} onClick={onPress}>
      {children}
    </button>
  );
}

function Buttons({ termId, r, answer, running, again }: { termId: string; r: SentRow; answer: WrittenFile | undefined; running: boolean; again: (item: QueueItem) => void }): ReactElement | null {
  const name = displayName(r.name);
  const { item } = r;
  if (item !== null && (r.state === "waiting" || r.state === "sending")) {
    return (
      <Act act="cancel" label={`Cancel ${name}`} title="Cancel" onPress={() => cancelUpload(termId, item.id)}>
        <Icon.X aria-hidden="true" />
      </Act>
    );
  }
  if (item !== null && r.state !== "sent") {
    return (
      <>
        {running ? (
          <Act act="again" label={`Try ${name} again`} title="Try again" onPress={() => again(item)}>
            <Icon.Refresh aria-hidden="true" />
          </Act>
        ) : null}
        <Act act="remove" label={`Remove ${name} from the list`} title="Remove" onPress={() => removeUpload(termId, item.id)}>
          <Icon.X aria-hidden="true" />
        </Act>
      </>
    );
  }
  return (
    <>
      {!running ? (
        <PasteButton termId={termId} text="" icon={{ name: r.name }} blocked={ENDED_PROMPT} />
      ) : answer === undefined ? null : (
        <PasteButton termId={termId} text={answer.path} answer={answer} icon={{ name: r.name }} />
      )}
      {running && r.stored !== null ? <DeleteSent termId={termId} stored={r.stored} /> : null}
    </>
  );
}

/** Many at once: how far they are, and what is left to do about those that failed. */
function BatchLine({ termId, batch, again }: { termId: string; batch: Batch; again: (items: readonly QueueItem[]) => void }): ReactElement {
  const { total, through, failed, sent } = batch;
  const going = through < total;
  return (
    <div className="kb-filesrail__batch" data-testid="files-batch">
      <span role="status">{going ? `Sending ${through + 1} of ${total}` : failed.length > 0 ? `${failed.length} not sent` : `${sent} sent`}</span>
      {going ? (
        <button type="button" className="kb-panel__btn" data-act="cancel-all" onClick={() => cancelUploads(termId)}>
          Cancel all
        </button>
      ) : failed.length > 0 ? (
        <button type="button" className="kb-panel__btn" data-act="again-all" onClick={() => again(failed)}>
          Try all again
        </button>
      ) : null}
    </div>
  );
}

export interface YouSentProps {
  termId: string;
  running: boolean;
  sent: SentList;
  adding: Adding;
  setAdding: (next: Adding) => void;
  onFromKb: () => void;
  mediaOptions?: MediaCacheOptions;
}

export function YouSent({ termId, running, sent, adding, setAdding, onFromKb, mediaOptions }: YouSentProps): ReactElement {
  const again = useRailAgain();
  const opener = useFileOpen(mediaOptions);
  const off = useOffPrompt(termId);
  const [find, setFind] = useDraft(termId, "sent-find");
  const box = useRef<HTMLDivElement>(null);

  // "Show in Files" of "Just attached": once there is a list to see.
  const want = useWantAttached(termId);
  useEffect(() => {
    if (want === null || sent.loading) return;
    const list = box.current?.querySelector<HTMLElement>('[data-testid="sent-list"]');
    list?.scrollIntoView?.({ block: "nearest" });
    if (want === "focus") list?.querySelector<HTMLElement>("button:not(:disabled)")?.focus({ preventScroll: true });
    attachedShown(termId);
  }, [want, sent.loading, termId]);

  const { rows, dir, kb } = sent;
  const needle = rows.length > FIND_OVER ? find.trim().toLowerCase() : "";
  const items = rows
    .filter((r) => needle === "" || r.name.toLowerCase().includes(needle))
    .map((r) => {
      const answer = answerOf(dir, r);
      return { r, answer, file: openFileOf(termId, running, r, answer, kb) };
    });
  const files = items.flatMap((i) => i.file ?? []);

  let body: ReactElement;
  if (sent.loading && rows.length === 0) body = <StateCard kind="loading" size="inline" title="Loading the files" />;
  else if (sent.failed && rows.length === 0) body = <StateCard kind="degraded" size="inline" title="Could not read the list." actions={[{ label: "Try again", key: "retry", onClick: sent.retry }]} />;
  else if (rows.length === 0) body = <p className="kb-rlist__empty">Nothing sent yet.</p>;
  else if (items.length === 0) body = <p className="kb-rlist__empty">No file has that name.</p>;
  else {
    body = (
      <ShortList items={items} keyOf={({ r }) => r.key} testId="sent-list">
        {({ r, answer, file }) => {
          const notOn = r.stored !== null && off.has(r.stored);
          return (
            <FileRow
              file={file ?? { name: r.name, bytes: r.bytes, href: r.key }}
              pictures={file === null ? null : opener.pictures}
              name={r.name}
              testId="sent-row"
              state={r.state}
              bad={r.state === "failed" || notOn || (r.state === "sent" && r.why !== null)}
              sub={<Line r={r} off={notOn} />}
              onOpen={file === null ? undefined : () => opener.open(file, files)}
            >
              <Buttons termId={termId} r={r} answer={answer} running={running} again={(item) => void again([item])} />
            </FileRow>
          );
        }}
      </ShortList>
    );
  }
  return (
    <div ref={box} className="kb-rlist__list" data-testid="files-sent">
      {running ? <AddMenu termId={termId} adding={adding} setAdding={setAdding} onFromKb={onFromKb} /> : <p className="kb-panel__hint" data-testid="files-not-running">{ENDED_ADD}</p>}
      {sent.batch === null ? null : <BatchLine termId={termId} batch={sent.batch} again={(items) => void again(items)} />}
      {rows.length > FIND_OVER ? (
        <input type="search" className="kb-panel__field" data-testid="sent-find" aria-label="Find by name" placeholder="Find by name" value={find} onChange={(e) => setFind(e.target.value)} />
      ) : null}
      {body}
      {sent.failed && rows.length > 0 ? <p className="kb-panel__err">The files from before could not be read.</p> : null}
      {sent.truncated ? <p className="kb-panel__hint">There are more files than are shown.</p> : null}
      {opener.layer}
    </div>
  );
}
