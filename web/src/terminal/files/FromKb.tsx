// "From kb" of the menu Add: the files that were sent or kept before, from any session, in the large layer. A press
// reads one; Add sends it into this terminal and writes it on the prompt. The list is the one of
// `GET /api/terms/files/kept` (key ["term","files","kept"]), asked again after an upload and after a Keep, and when
// the page about a file was indexed (`api/queryClient.ts`). Names and server words are DATA: text nodes through
// `displayName`.

import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import { invalidateNow } from "../../api/eventRefresh";
import { toast } from "../../lib/toast";
import { writeRefs, writtenSentence } from "../attach/attach";
import { askFocus } from "../focusIntent";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { sessionHref } from "../rail/knowledge/knowledgeRows";
import { displayName } from "./displayName";
import { useFileOpen, type OpenFile } from "./fileOpen";
import { FileRow } from "./FileRow";
import { downloadKept, keptHref, uploadMessage } from "./filesApi";
import { fetchKeptPage, KEPT_KEY, KEPT_NOT_CONFIGURED, KEPT_ROWS_CAP, KEPT_STALE_MS } from "./keptApi";
import { keptOrigin, type KeptOrigin, type KeptRow } from "./keptOrigin";
import { sendKeptToTerminal } from "./keptSend";
import { LIST_SCROLLER, ListLayer } from "./ListLayer";
import { noteOffPrompt } from "./offPrompt";
import { errText, fmtBytes, When } from "./railShared";
import { currentUploadTransport, noteSent } from "./uploadRunner";
import { useRunning } from "./useRunning";
import { PageInKb } from "./YouSent";

/** Add: the bytes go into the terminal first, then on the prompt. */
function AddKept({ termId, f, onDone, icon = false }: { termId: string; f: KeptRow; onDone: () => void; icon?: boolean }): ReactElement {
  const [busy, setBusy] = useState(false);
  const qc = useQueryClient();
  const { harness, onPasted } = useTermRail();
  const go = async (): Promise<void> => {
    setBusy(true);
    try {
      const a = await sendKeptToTerminal(termId, f, { transport: currentUploadTransport() });
      noteSent(termId, f.name, a);
      invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
      const written = await writeRefs(termId, [a], { harness, qc });
      onDone();
      if (written.length === 0) {
        noteOffPrompt(termId, [a.path.slice(a.path.lastIndexOf("/") + 1)]);
        return;
      }
      toast.ok(writtenSentence(harness, written));
      if (onPasted === undefined) askFocus(termId);
      else onPasted();
    } catch (e) {
      toast.err(`${displayName(f.name)}: ${uploadMessage(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <button type="button" className={icon ? "kb-rlist__act" : "kb-panel__btn"} data-act="kept-send" disabled={busy} aria-label={icon ? `Add ${displayName(f.name)}` : undefined} title={icon ? "Add" : undefined} onClick={() => void go()}>
      {icon ? <Icon.Plus aria-hidden="true" /> : "Add"}
    </button>
  );
}

function openFileOf(termId: string, f: KeptRow, kb: string, origin: KeptOrigin, onDone: () => void): OpenFile {
  return {
    fixed: true,
    name: f.name,
    bytes: f.size,
    href: keptHref(termId, f.id),
    save: () => downloadKept(termId, f.id, f.name).catch((e: unknown) => void toast.err(`${displayName(f.name)}: ${errText(e, "Could not download the file.")}`)),
    put: () => <AddKept key={f.id} termId={termId} f={f} onDone={onDone} />,
    more: () => (
      <>
        {kb === "" || f.stub_rel === "" ? null : <PageInKb kb={kb} rel={f.stub_rel} />}
        {origin.session === null ? null : (
          <a className="kb-panel__btn" data-act="kept-session" href={sessionHref(origin.session)} target="_blank" rel="noreferrer noopener">
            Its session
          </a>
        )}
      </>
    ),
  };
}

/** `onDone`: one was added. */
export function FromKb({ onClose, onDone, mediaOptions }: { onClose: () => void; onDone: () => void; mediaOptions?: MediaCacheOptions }): ReactElement {
  const { termId, sid, presumed, onPasted } = useTermRail();
  const phone = onPasted !== undefined;
  const { terms } = useRunning(termId);
  const [filter, setFilter] = useState("");
  const opener = useFileOpen(mediaOptions, !phone);
  const q = useInfiniteQuery({
    queryKey: KEPT_KEY,
    queryFn: ({ pageParam, signal }) => fetchKeptPage(pageParam, signal),
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next_cursor,
    staleTime: KEPT_STALE_MS,
    retry: false,
    refetchOnWindowFocus: false,
  });
  const pages = q.data?.pages ?? [];
  const kb = pages[0]?.kb ?? "";
  const rows: KeptRow[] = pages.flatMap((p) => p.items);
  const needle = filter.trim().toLowerCase();
  const items = rows
    .filter((r) => needle === "" || r.name.toLowerCase().includes(needle))
    .map((f) => {
      const origin = keptOrigin(f, { termId, sid, presumed, terms });
      return { f, origin, file: openFileOf(termId, f, kb, origin, onDone) };
    });
  const files = items.map((i) => i.file);
  let body: ReactElement;
  if (q.isPending) body = <StateCard kind="loading" size="inline" title="Loading the files" />;
  else if (q.isError && rows.length === 0) {
    body =
      q.error instanceof DriveError && q.error.type === KEPT_NOT_CONFIGURED ? (
        <StateCard kind="empty" size="inline" title="This kb has no place for files yet" />
      ) : (
        <StateCard kind="degraded" size="inline" title="Could not read the list." actions={[{ label: "Try again", key: "retry", onClick: () => void q.refetch() }]} />
      );
  } else if (items.length === 0) body = <p className="kb-rlist__empty">{rows.length === 0 ? "Nothing in kb yet. A file you add is kept there." : "No file has that name."}</p>;
  else {
    body = (
      <ul className="kb-rlist__rows" data-testid="kept-list">
        {items.map(({ f, origin, file }) => (
          <FileRow
            key={f.id}
            file={file}
            pictures={opener.pictures}
            scroller={LIST_SCROLLER}
            testId="kept-row"
            current={opener.current === file.href}
            sub={
              <>
                {fmtBytes(f.size)} <When unix={f.kept_at} /> · {origin.from}
              </>
            }
            onOpen={() => opener.open(file, files)}
          >
            <AddKept termId={termId} f={f} onDone={onDone} icon />
          </FileRow>
        ))}
      </ul>
    );
  }
  return (
    <ListLayer title="Add from kb" phone={phone} file={opener.layer} onClose={onClose} testId="files-from-kb">
      <input type="search" className="kb-panel__field" data-testid="kept-filter" aria-label="Find by name" placeholder="Find by name" value={filter} onChange={(e) => setFilter(e.target.value)} />
      {body}
      {needle !== "" && q.hasNextPage ? <p className="kb-panel__hint">Only the files loaded so far are looked through.</p> : null}
      {q.hasNextPage ? (
        <button type="button" className="kb-panel__btn" data-testid="kept-more" disabled={q.isFetchingNextPage} onClick={() => void q.fetchNextPage()}>
          Load more
        </button>
      ) : null}
      {pages[0]?.truncated === true ? (
        <p className="kb-panel__hint" data-testid="kept-truncated">
          Showing the newest {KEPT_ROWS_CAP} files.
        </p>
      ) : null}
    </ListLayer>
  );
}
