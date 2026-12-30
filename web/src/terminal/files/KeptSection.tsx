// FXKEPT — "Kept in kb": the files this operator kept in the files corpus,
// newest first, from every session: the name opens the original, Page in kb is
// the page about it (the stub's permalink), and Send to this terminal uploads
// it again into the terminal's up/ directory and writes it on the prompt. A
// query over the global kept list (key ["term","files","kept"], finite
// staleTime), asked again on the tab's Refresh, after a Keep, and when the page
// about a file was indexed (`api/queryClient.ts`). While the files attached to
// this terminal are listed above, they are left out here. File bytes are never
// held here (#23). Names and server words are DATA, rendered as text nodes
// through `displayName`.

import { useInfiniteQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState, type ReactElement, type ReactNode } from "react";
import { StateCard } from "@kb/ui/StateCard";
import { invalidateNow } from "../../api/eventRefresh";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { FsEntry } from "../../api/generated/FsEntry";
import type { TermRow } from "../../api/terms";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { artifactHref } from "../../lib/artifactHref";
import { toast } from "../../lib/toast";
import { writeRefs, writtenSentence } from "../attach/attach";
import { useDraft } from "../drafts";
import type { MediaCacheOptions } from "../gfx/media";
import { DriveError } from "../phone/driveApi";
import { useTermRail } from "../rail/context";
import { sessionHref } from "../rail/knowledge/knowledgeRows";
import { withoutAttached } from "./attachedModel";
import { displayName } from "./displayName";
import { FileName, useFileOpen, type OpenFile } from "./fileOpen";
import { downloadKept, FILE_CAP_MESSAGE, FILE_MAX_BYTES, keptHref, uploadMessage } from "./filesApi";
import { fetchKeptPage, KEPT_KEY, KEPT_NOT_CONFIGURED, KEPT_ROWS_CAP, KEPT_STALE_MS } from "./keptApi";
import { keptOrigin, type KeptOrigin, type KeptRow as Kept } from "./keptOrigin";
import { sendKeptToTerminal } from "./keptSend";
import { addRecent } from "./recentStore";
import { currentUploadTransport } from "./uploadRunner";
import { DownloadKept, errText, fmtBytes, PasteButton, RowList, When } from "./railShared";

const SEND_CANCELLED = "Send cancelled. The file may already be in up/.";

function KeptRow({ termId, kb, f, origin, blocked, open }: { termId: string; kb: string; f: Kept; origin: KeptOrigin; blocked?: string; open: (file: OpenFile) => void }): ReactElement {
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
  const file: OpenFile = {
    fixed: true,
    name: f.name,
    bytes: f.size,
    href: keptHref(termId, f.id),
    save: () => downloadKept(termId, f.id, f.name).catch((e: unknown) => void toast.err(`${displayName(f.name)}: ${errText(e, "Could not download the original.")}`)),
  };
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
      const written = await writeRefs(termId, [a], { harness, qc });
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
        <FileName file={file} open={open} />
        <span className="kb-filesrail__meta">
          {fmtBytes(f.size)} <When unix={f.kept_at} />
          {f.indexed ? " · content indexed" : ""}
        </span>
      </div>
      <p className="kb-filesrail__meta" data-testid="kept-origin">
        From: {origin.from}
        {origin.session !== null ? (
          <>
            {" "}
            <a className="kb-filesrail__link" data-act="kept-session" href={sessionHref(origin.session)} target="_blank" rel="noreferrer noopener">
              Session
            </a>
          </>
        ) : null}
      </p>
      <div className="kb-filesrail__tools">
        <button type="button" className="kb-filesrail__btn" data-act="kept-send" disabled={busy || blocked !== undefined} title={blocked} onClick={() => void send()}>
          Send to this terminal
        </button>
        {busy ? (
          <button type="button" className="kb-filesrail__btn kb-filesrail__btn--quiet" data-act="kept-send-cancel" onClick={() => abort.current?.abort()}>
            Cancel
          </button>
        ) : null}
        <DownloadKept termId={termId} id={f.id} name={f.name} label="Download" act="kept-download" />
        {kb !== "" && f.stub_rel !== "" ? (
          <a className="kb-filesrail__btn" data-act="kept-open" href={artifactHref(kb, f.stub_rel)} target="_blank" rel="noreferrer noopener">
            Page in kb
          </a>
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

export interface KeptSectionProps {
  termId: string;
  /** Every terminal, for the names; null while they are not known. */
  terms?: readonly TermRow[] | null;
  /** What the list above shows as attached to this terminal; null when there is no such list. */
  attached?: readonly FsEntry[] | "wait" | null;
  /** Why nothing can be sent to this terminal. */
  blocked?: string;
  mediaOptions?: MediaCacheOptions;
}

const NO_PLACE = "This kb has no place for files yet";

export function KeptSection(props: KeptSectionProps): ReactElement {
  // The daemon has said that it has no files corpus: the list could only be refused.
  if (knownIdentity()?.terminal?.files === null) {
    return (
      <Section heading="Kept in kb, all sessions">
        <StateCard kind="empty" size="inline" title={NO_PLACE} />
      </Section>
    );
  }
  return <KeptList {...props} />;
}

function Section({ heading, children }: { heading: string; children: ReactNode }): ReactElement {
  return (
    <section className="kb-filesrail__section" aria-label={heading} data-testid="kept-section">
      <h3 className="kb-filesrail__h">{heading}</h3>
      {children}
    </section>
  );
}

function KeptList({ termId, terms = null, attached = null, blocked, mediaOptions }: KeptSectionProps): ReactElement {
  const { sid, presumed } = useTermRail();
  const [filter, setFilter] = useDraft(termId, "kept-filter");
  const opener = useFileOpen(mediaOptions);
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
  const truncated = pages[0]?.truncated === true;
  const loaded: Kept[] = pages.flatMap((p) => p.items);
  const rows: Kept[] = attached === null ? loaded : withoutAttached(loaded, termId, attached);
  // A file of this terminal that is not attached to it (kept from its folder) stays, and the heading does not deny it.
  const heading = attached !== null && !rows.some((f) => f.term_id === termId) ? "Kept in kb, other sessions" : "Kept in kb, all sessions";
  const needle = filter.trim().toLowerCase();
  const shown = needle === "" ? rows : rows.filter((r) => r.name.toLowerCase().includes(needle));
  const more = q.hasNextPage ? (
    <div className="kb-filesrail__tools">
      <button type="button" className="kb-filesrail__btn" data-testid="kept-more" disabled={q.isFetchingNextPage} onClick={() => void q.fetchNextPage()}>
        Load more
      </button>
    </div>
  ) : null;
  let body: ReactElement;
  if (q.isPending) {
    body = <StateCard kind="loading" size="inline" title="Loading kept files" />;
  } else if (q.isError) {
    const err = q.error;
    body =
      err instanceof DriveError && err.type === KEPT_NOT_CONFIGURED ? (
        <StateCard kind="empty" size="inline" title={NO_PLACE} />
      ) : (
        <StateCard kind="degraded" size="inline" title="Could not list the kept files" reason={err instanceof DriveError && err.status > 0 ? `The server answered ${err.status}. Use Refresh to try again.` : "Request failed. Use Refresh to try again."} />
      );
  } else if (shown.length === 0) {
    const empty =
      loaded.length === 0 ? (
        <StateCard kind="empty" size="inline" title="Nothing kept in kb yet" reason="A file you upload is kept, and so is one you keep from Browse folders." />
      ) : rows.length === 0 ? (
        <StateCard kind="empty" size="inline" title={q.hasNextPage ? "The newest kept files are all from this terminal" : "No files from other sessions yet"} />
      ) : (
        <StateCard kind="empty" size="inline" title="No kept file matches that name" />
      );
    body = (
      <>
        {empty}
        {more}
      </>
    );
  } else {
    body = (
      <RowList
        items={shown}
        what="kept files"
        testId="kept-list"
        after={more}
        row={(f) => <KeptRow key={f.id} termId={termId} kb={kb} f={f} origin={keptOrigin(f, { termId, sid, presumed, terms })} blocked={blocked} open={opener.open} />}
      />
    );
  }
  return (
    <Section heading={heading}>
      <input
        type="search"
        className="kb-filesrail__input"
        data-testid="kept-filter"
        aria-label="Filter kept files by name"
        placeholder="Filter by name"
        value={filter}
        onChange={(e) => setFilter(e.target.value)}
      />
      {body}
      {truncated ? (
        <p className="kb-filesrail__hint" data-testid="kept-truncated">
          Showing the newest {KEPT_ROWS_CAP} kept files
        </p>
      ) : null}
      {needle !== "" && q.hasNextPage ? <p className="kb-filesrail__hint">The filter looks only at the files loaded so far.</p> : null}
      {opener.layer}
    </Section>
  );
}
