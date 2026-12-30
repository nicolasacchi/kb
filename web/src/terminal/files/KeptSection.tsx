// FXKEPT — "Kept in kb": the files this operator kept in the files corpus,
// newest first, so they can be found again after a reload: Download (the
// stored original), Open in kb (the stub's permalink) and Send to this
// terminal (re-upload into the terminal's up/ directory, then write it on the
// prompt). A query over the global kept list (key ["term","files","kept"],
// finite staleTime, manual refresh, invalidated by a successful Keep); file
// bytes are never held here (#23). Names and server words are DATA, rendered
// as text nodes through `displayName`.

import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { invalidateNow } from "../../api/eventRefresh";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { KeptFile } from "../../api/generated/KeptFile";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { artifactHref } from "../../lib/artifactHref";
import { toast } from "../../lib/toast";
import { writeRefs, writtenSentence } from "../attach/attach";
import { useDraft } from "../drafts";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { displayName } from "./displayName";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES, uploadMessage } from "./filesApi";
import { fetchKeptPage, KEPT_KEY, KEPT_NOT_CONFIGURED, KEPT_ROWS_CAP, KEPT_STALE_MS } from "./keptApi";
import { sendKeptToTerminal } from "./keptSend";
import { addRecent } from "./recentStore";
import { currentUploadTransport } from "./uploadRunner";
import { DownloadKept, fmtBytes, fmtTime, PasteButton } from "./railShared";

const SEND_CANCELLED = "Send cancelled. The file may already be in up/.";

function KeptRow({ termId, kb, f }: { termId: string; kb: string; f: KeptFile }): ReactElement {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [sent, setSent] = useState<FileUploadAnswer | null>(null);
  const qc = useQueryClient();
  const { harness, onPasted } = useTermRail();
  // The in-flight send's controller; Cancel and unmount abort it.
  const abort = useRef<AbortController | null>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      abort.current?.abort();
    };
  }, []);
  const tooBig = f.size > FILE_MAX_BYTES;
  const send = async (): Promise<void> => {
    setSent(null);
    setErr(null);
    if (tooBig) {
      setErr(FILE_CAP_MESSAGE);
      return;
    }
    const ac = new AbortController();
    abort.current = ac;
    setBusy(true);
    try {
      const a = await sendKeptToTerminal(termId, f, { transport: currentUploadTransport(), signal: ac.signal });
      addRecent(termId, a);
      // The same up/ listing key the Files tab's own uploads refresh.
      invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
      if (alive.current) setSent(a);
      // Cancelled too late: the file is there (the button writes it), but it was not wanted on the prompt.
      if (ac.signal.aborted) return;
      const written = await writeRefs(termId, [a], { harness });
      if (written.length > 0) {
        toast.ok(writtenSentence(harness, written));
        onPasted?.();
      }
    } catch (e) {
      if (ac.signal.aborted || (e instanceof DOMException && e.name === "AbortError")) {
        // A cancel is not a failure, but the upload may have landed first.
        invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
        if (alive.current) setErr(SEND_CANCELLED);
      } else {
        const msg = uploadMessage(e);
        if (alive.current) setErr(msg);
        toast.err(`${displayName(f.name)}: ${msg}`);
      }
    } finally {
      if (abort.current === ac) abort.current = null;
      if (alive.current) setBusy(false);
    }
  };
  return (
    <li className="kb-filesrail__row" data-testid="kept-row" data-id={f.id}>
      <div className="kb-filesrail__rowhead">
        <span className="kb-filesrail__name">{displayName(f.name)}</span>
        <span className="kb-filesrail__meta">
          {fmtBytes(f.size)} {fmtTime(f.kept_at)}
          {f.indexed ? " · content indexed" : ""}
        </span>
      </div>
      <div className="kb-filesrail__tools">
        <DownloadKept termId={termId} id={f.id} name={f.name} label="Download" act="kept-download" />
        {kb !== "" && f.stub_rel !== "" ? (
          <a className="kb-filesrail__btn" data-act="kept-open" href={artifactHref(kb, f.stub_rel)} target="_blank" rel="noreferrer noopener">
            Open in kb
          </a>
        ) : null}
        <button type="button" className="kb-filesrail__btn" data-act="kept-send" disabled={busy} onClick={() => void send()}>
          Send to this terminal
        </button>
        {busy ? (
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="kept-send-cancel" onClick={() => abort.current?.abort()}>
            Cancel
          </button>
        ) : null}
      </div>
      {tooBig ? <p className="kb-filesrail__hint">{FILE_CAP_MESSAGE}</p> : null}
      {err === SEND_CANCELLED ? (
        <p className="kb-filesrail__hint" role="status" data-testid="kept-send-cancelled">
          {err}
        </p>
      ) : err !== null ? (
        <p className="kb-filesrail__err" role="alert" data-testid="kept-send-error">
          {displayName(err)}
        </p>
      ) : null}
      {sent !== null ? (
        <div className="kb-filesrail__result" data-testid="kept-sent">
          <code className="kb-filesrail__path" data-testid="kept-runner-path">
            {displayName(sent.path)}
          </code>
          <PasteButton termId={termId} text={sent.path} answer={sent} />
        </div>
      ) : null}
    </li>
  );
}

export function KeptSection({ termId }: { termId: string }): ReactElement {
  const [filter, setFilter] = useDraft(termId, "kept-filter");
  // The daemon has said that it has no files corpus: the list could only be refused. Refresh asks all the same.
  const none = knownIdentity()?.terminal?.files === null;
  const q = useInfiniteQuery({
    enabled: !none,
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
  const truncated = pages[0]?.truncated === true;
  const rows = pages.flatMap((p) => p.items);
  const needle = filter.trim().toLowerCase();
  const shown = needle === "" ? rows : rows.filter((r) => r.name.toLowerCase().includes(needle));
  let body: ReactElement;
  if (none && q.isPending && !q.isFetching) {
    body = <StateCard kind="degraded" size="inline" title="Keeping files in kb is not configured" />;
  } else if (q.isPending) {
    body = <StateCard kind="loading" size="inline" title="Loading kept files" />;
  } else if (q.isError) {
    const err = q.error;
    body =
      err instanceof DriveError && err.type === KEPT_NOT_CONFIGURED ? (
        <StateCard kind="degraded" size="inline" title="Keeping files in kb is not configured" reason={displayName(err.detail)} />
      ) : (
        <StateCard kind="degraded" size="inline" title="Could not list the kept files" reason={err instanceof DriveError && err.status > 0 ? `The server answered ${err.status}. Use Refresh to try again.` : "Request failed. Use Refresh to try again."} />
      );
  } else if (rows.length === 0) {
    body = <StateCard kind="empty" size="inline" title="Nothing kept in kb yet" reason="Use Keep in kb on a file below, or upload one." />;
  } else if (shown.length === 0) {
    body = <StateCard kind="empty" size="inline" title="No kept file matches that name" />;
  } else {
    body = (
      <ul className="kb-filesrail__list" data-testid="kept-list">
        {shown.map((f) => (
          <KeptRow key={f.id} termId={termId} kb={kb} f={f} />
        ))}
      </ul>
    );
  }
  return (
    <section className="kb-filesrail__section" aria-label="Kept in kb" data-testid="kept-section">
      <h3 className="kb-filesrail__h">Kept in kb</h3>
      <div className="kb-filesrail__tools">
        <input
          type="search"
          className="kb-filesrail__input"
          data-testid="kept-filter"
          aria-label="Filter kept files by name"
          placeholder="Filter by name"
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
        />
        <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-testid="kept-refresh" disabled={q.isFetching} onClick={() => void q.refetch()}>
          Refresh
        </button>
      </div>
      {body}
      {q.hasNextPage ? (
        <div className="kb-filesrail__tools">
          <button type="button" className="kb-filesrail__btn" data-testid="kept-more" disabled={q.isFetchingNextPage} onClick={() => void q.fetchNextPage()}>
            Load more
          </button>
        </div>
      ) : null}
      {truncated ? (
        <p className="kb-filesrail__hint" data-testid="kept-truncated">
          Showing the newest {KEPT_ROWS_CAP} kept files
        </p>
      ) : null}
      {needle !== "" && q.hasNextPage ? <p className="kb-filesrail__hint">The filter looks only at the files loaded so far.</p> : null}
    </section>
  );
}
