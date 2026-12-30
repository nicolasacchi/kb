// SHAREFILE — the two designed states /send-file shows after the OS share
// sheet handed the daemon a non-text file (`POST /capture`, see
// `crates/kb-server/src/terminal/share_file.rs`). `share-state-shared` lists
// what was kept (the kept list filtered by the ids in the URL, no new
// endpoint) with a terminal picker and a per-row "Send to terminal" over the
// existing kept path; `share-state-not-kept` says why nothing was kept.

import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { invalidateNow } from "../../api/eventRefresh";
import type { KeptFile } from "../../api/generated/KeptFile";
import type { TermRow } from "../../api/terms";
import { termHarness, UNKNOWN_FACT } from "../hub/termHub";
import { toast } from "../../lib/toast";
import { useTerms } from "../useTerms";
import { displayName } from "../files/displayName";
import { writeRefs, writtenSentence } from "../attach/attach";
import { uploadMessage } from "../files/filesApi";
import { fetchKeptPage } from "../files/keptApi";
import { sendKeptToTerminal } from "../files/keptSend";
import { addRecent } from "../files/recentStore";
import { currentUploadTransport } from "../files/uploadRunner";
import { formatBytes } from "./sendFileModel";
import { refusalSentence, type Reason } from "./sharedParams";

const isOpen = (t: TermRow): boolean => !t.pane_dead && !t.stale && t.ended === undefined;

function termLabel(t: TermRow): string {
  const base = typeof t.cwd === "string" ? (t.cwd.split("/").filter(Boolean).pop() ?? t.cwd) : UNKNOWN_FACT;
  return `${termHarness(t)} · ${displayName(base)} (${t.id})`;
}

/** The indexer lags the write by a debounce: poll the list this many times for ids it has not listed yet. */
const MAX_POLLS = 8;
const POLL_MS = 1500;

export function SharedNotKept({ reason }: { reason: Reason }): ReactElement {
  return (
    <div className="kb-sendfile__card" data-testid="share-state-not-kept" data-reason={reason}>
      <h2 className="kb-sendfile__h">Not kept</h2>
      <p className="kb-sendfile__meta" data-testid="share-not-kept-text">
        {refusalSentence(reason)}
      </p>
      <Link className="kb-sendfile__btn kb-sendfile__btn--quiet" to="/">
        Back to kb
      </Link>
    </div>
  );
}

function SharedRow({ id, item, termId, harness }: { id: string; item: KeptFile | undefined; termId: string | null; harness: string }): ReactElement {
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  /** The file is on the prompt of `to`. */
  const [note, setNote] = useState<{ text: string; to: string } | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const send = async (): Promise<void> => {
    if (item === undefined || termId === null) return;
    setBusy(true);
    setNote(null);
    setErr(null);
    try {
      const a = await sendKeptToTerminal(termId, item, { transport: currentUploadTransport() });
      addRecent(termId, a);
      invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
      const written = await writeRefs(termId, [a], { harness });
      if (written.length > 0) setNote({ text: writtenSentence(harness, written), to: termId });
    } catch (e) {
      const msg = uploadMessage(e);
      setErr(msg);
      toast.err(`${displayName(item.name)}: ${msg}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <li className="kb-sendfile__row" data-testid="shared-row" data-id={id}>
      <div className="kb-sendfile__rowhead">
        <span className="kb-sendfile__name">{item === undefined ? "Shared file" : displayName(item.name === "" ? "file" : item.name)}</span>
        {item !== undefined ? <span className="kb-sendfile__size">{formatBytes(item.size)}</span> : null}
      </div>
      <p className="kb-sendfile__ok" data-testid="shared-caption">
        Kept in kb
        {item === undefined ? ". Still being indexed; it will show in the Files tab shortly." : ""}
      </p>
      <div className="kb-sendfile__tools">
        <button
          type="button"
          className="kb-sendfile__btn kb-sendfile__btn--primary"
          data-testid="shared-send"
          disabled={busy || item === undefined || termId === null}
          onClick={() => void send()}
        >
          {busy ? "Sending" : "Send to terminal"}
        </button>
      </div>
      {note !== null ? (
        <>
          <p className="kb-sendfile__meta" role="status" data-testid="shared-note">
            {note.text}
          </p>
          <Link className="kb-sendfile__btn kb-sendfile__btn--quiet" to={`/terminals/${encodeURIComponent(note.to)}`} data-testid="shared-open-terminal">
            Open the terminal
          </Link>
        </>
      ) : null}
      {err !== null ? (
        <p className="kb-sendfile__err" role="alert" data-testid="shared-error">
          {displayName(err)}
        </p>
      ) : null}
    </li>
  );
}

export function SharedKept({ ids, of = null, skipped = null }: { ids: readonly string[]; of?: number | null; skipped?: "too-large" | null }): ReactElement {
  const { terms } = useTerms();
  const open = useMemo(() => terms.filter(isOpen), [terms]);
  const [picked, setPicked] = useState<string | null>(null);
  const termId = picked !== null && open.some((t) => t.id === picked) ? picked : open.length === 1 ? open[0].id : null;
  const chosen = open.find((t) => t.id === termId);
  const key = ids.join(",");
  const q = useQuery({
    queryKey: ["term", "files", "shared", key],
    queryFn: ({ signal }) => fetchKeptPage(null, signal),
    retry: false,
    staleTime: 0,
    refetchOnWindowFocus: false,
    refetchInterval: (query) => {
      const items = query.state.data?.items ?? [];
      const all = ids.every((id) => items.some((i) => i.id === id));
      return all || query.state.dataUpdateCount >= MAX_POLLS || query.state.status === "error" ? false : POLL_MS;
    },
  });
  const byId = useMemo(() => new Map((q.data?.items ?? []).map((i) => [i.id, i])), [q.data]);
  // Keep the picker honest if the open terminal list changes under it.
  useEffect(() => {
    if (picked !== null && !open.some((t) => t.id === picked)) setPicked(null);
  }, [open, picked]);
  return (
    <div className="kb-sendfile__card" data-testid="share-state-shared">
      <h2 className="kb-sendfile__h">{ids.length === 1 ? "Shared file kept" : `${ids.length} shared files kept`}</h2>
      {of !== null ? (
        <p className="kb-sendfile__meta" data-testid="shared-partial">
          Kept {ids.length} of {of} shared files.
          {skipped === null ? " The rest were not kept (the files corpus may be full, or the bytes were identical)." : ""}
        </p>
      ) : null}
      {skipped !== null ? (
        <p className="kb-sendfile__meta" data-testid="shared-skipped">
          Files over the 32 MiB limit were skipped.
          {of !== null ? " Any others were not kept (the files corpus may be full, or the bytes were identical)." : ""}
        </p>
      ) : null}
      <ul className="kb-sendfile__list">
        {ids.map((id) => (
          <SharedRow key={id} id={id} item={byId.get(id)} termId={termId} harness={chosen === undefined ? "" : termHarness(chosen)} />
        ))}
      </ul>
      {open.length > 0 ? (
        <label className="kb-sendfile__field">
          Send to terminal
          <select value={termId ?? ""} data-testid="shared-terminal" onChange={(e) => setPicked(e.target.value === "" ? null : e.target.value)}>
            {termId === null ? <option value="">Choose a terminal</option> : null}
            {open.map((t) => (
              <option key={t.id} value={t.id}>
                {termLabel(t)}
              </option>
            ))}
          </select>
        </label>
      ) : (
        <p className="kb-sendfile__meta" data-testid="shared-no-terminal">
          No terminal is open. The files are kept; start a terminal to send them.{" "}
          <Link className="kb-sendfile__btn kb-sendfile__btn--quiet" to="/terminals">
            Open Terminals
          </Link>
        </p>
      )}
    </div>
  );
}
