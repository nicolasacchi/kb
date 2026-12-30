// SHAREFILES — /send-file: confirm what was picked, choose the terminal, send
// it through the ONE way files come into a terminal (`attach/attach.ts`: uploaded,
// then written on its prompt, never Enter), then offer to open that terminal, or
// "Send path to a terminal" for another one. No fetch to any upload URL is made here.

import { useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useSearchParams } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../../hooks/useArtifactHost";
import { toast } from "../../lib/toast";
import type { TermRow } from "../../api/terms";
import { termHarness, UNKNOWN_FACT } from "../hub/termHub";
import { useTerms } from "../useTerms";
import { displayName } from "../files/displayName";
import { attachFiles, writtenSentence } from "../attach/attach";
import { pastePath } from "../files/filesApi";
import { useUploadQueue } from "../files/uploadRunner";
import { UploadEntry } from "./UploadEntry";
import { clearHandoff, peekHandoff } from "./handoff";
import { SharedKept, SharedNotKept } from "./SharedResult";
import { parseSharedParams, withoutSharedParams } from "./sharedParams";
import { buildRows, formatBytes, keepCaption, summarize, type SendRow } from "./sendFileModel";
import "./sendFile.css";

const isOpen = (t: TermRow): boolean => !t.pane_dead && !t.stale && t.ended === undefined;

function termLabel(t: TermRow): string {
  const base = typeof t.cwd === "string" ? (t.cwd.split("/").filter(Boolean).pop() ?? t.cwd) : UNKNOWN_FACT;
  return `${termHarness(t)} · ${displayName(base)} (${t.id})`;
}

function useOnline(): boolean {
  const [online, setOnline] = useState(() => (typeof navigator === "undefined" ? true : navigator.onLine !== false));
  useEffect(() => {
    const on = (): void => setOnline(true);
    const off = (): void => setOnline(false);
    window.addEventListener("online", on);
    window.addEventListener("offline", off);
    return () => {
      window.removeEventListener("online", on);
      window.removeEventListener("offline", off);
    };
  }, []);
  return online;
}

function Row({ row, onRemove, onRetry, canEdit, online }: { row: SendRow; onRemove: () => void; onRetry: () => void; canEdit: boolean; online: boolean }): ReactElement {
  const { file, status, message, result } = row;
  return (
    <li className="kb-sendfile__row" data-testid="send-row" data-status={status}>
      <div className="kb-sendfile__rowhead">
        <span className="kb-sendfile__name">{displayName(file.name === "" ? "file" : file.name)}</span>
        <span className="kb-sendfile__size">{formatBytes(file.size)}</span>
      </div>
      {status === "too-large" ? (
        <p className="kb-sendfile__err" data-testid="share-state-too-large">
          {message ?? "Over the 32 MiB per-file limit."} It will not be sent.
        </p>
      ) : null}
      {status === "refused" ? (
        <p className="kb-sendfile__err" data-testid="share-state-refused">
          Refused: {displayName(message ?? "")}
        </p>
      ) : null}
      {status === "error" ? (
        <p className="kb-sendfile__err" data-testid="send-row-error">
          {displayName(message ?? "")}
        </p>
      ) : null}
      {status === "queued" ? <p className="kb-sendfile__meta">Waiting</p> : null}
      {status === "uploading" ? <p className="kb-sendfile__meta">Uploading</p> : null}
      {status === "done" && result ? (
        <p className="kb-sendfile__ok" data-testid="send-row-kept" data-keep={result.kb.status}>
          Sent. {keepCaption(result.kb)}
        </p>
      ) : null}
      <div className="kb-sendfile__tools">
        {status === "error" ? (
          <button type="button" className="kb-sendfile__btn" data-testid="send-retry" disabled={!online} onClick={onRetry}>
            Retry
          </button>
        ) : null}
        {canEdit && (status === "ready" || status === "too-large" || status === "refused") ? (
          <button type="button" className="kb-sendfile__btn kb-sendfile__btn--quiet" data-testid="send-remove" onClick={onRemove}>
            Remove
          </button>
        ) : null}
      </div>
    </li>
  );
}

function SendPathMenu({ terms, path }: { terms: TermRow[]; path: string }): ReactElement {
  const [busy, setBusy] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);
  const send = async (t: TermRow): Promise<void> => {
    setBusy(t.id);
    setNote(null);
    try {
      await pastePath(t.id, path);
      setNote(`Path pasted into ${termLabel(t)}. Press Enter there yourself.`);
    } catch (e) {
      const msg = e instanceof Error ? e.message : "Could not send the path.";
      setNote(msg);
      toast.err(msg);
    } finally {
      setBusy(null);
    }
  };
  return (
    <details className="kb-sendfile__menu" data-testid="send-path-menu">
      <summary className="kb-sendfile__btn">Send path to a terminal</summary>
      <ul className="kb-sendfile__menulist">
        {terms.map((t) => (
          <li key={t.id}>
            <button
              type="button"
              className="kb-sendfile__btn"
              data-testid="send-path-target"
              data-term={t.id}
              disabled={busy !== null}
              onClick={() => void send(t)}
            >
              {termLabel(t)}
            </button>
          </li>
        ))}
      </ul>
      {note ? (
        <p className="kb-sendfile__meta" role="status" data-testid="send-path-note">
          {note}
        </p>
      ) : null}
    </details>
  );
}

function SendFileBody(): ReactElement {
  const qc = useQueryClient();
  const [params] = useSearchParams();
  const online = useOnline();
  const { terms, isLoading } = useTerms();
  const open = useMemo(() => terms.filter(isOpen), [terms]);
  // StrictMode renders twice: read without clearing, clear in an effect.
  const [files, setFiles] = useState<File[]>(() => peekHandoff());
  useEffect(() => clearHandoff(), []);
  const [picked, setPicked] = useState<string | null>(null);
  const [sentTo, setSentTo] = useState<string | null>(null);
  /** What stands on the terminal's prompt now. */
  const [said, setSaid] = useState<string | null>(null);
  const addInput = useRef<HTMLInputElement | null>(null);

  const wanted = params.get("term");
  const dest = sentTo ?? picked ?? (wanted !== null && open.some((t) => t.id === wanted) ? wanted : open.length === 1 ? open[0].id : null);
  const queue = useUploadQueue(dest ?? "");
  const rows = useMemo(() => buildRows(files, sentTo === null ? [] : queue.items), [files, queue.items, sentTo]);
  const sum = summarize(rows);
  const locked = sentTo !== null;

  if (isLoading) return <StateCard kind="loading" title="Loading terminals" />;
  if (files.length === 0) {
    return (
      <div className="kb-sendfile__card" data-testid="share-state-empty">
        <h2 className="kb-sendfile__h">No files selected</h2>
        <p className="kb-sendfile__meta">Choose the files to send. They are kept in kb through a terminal.</p>
        <UploadEntry variant="compact" term={wanted ?? undefined} />
      </div>
    );
  }
  if (open.length === 0) {
    return (
      <div className="kb-sendfile__card" data-testid="share-state-no-terminal">
        <h2 className="kb-sendfile__h">No open terminal</h2>
        <p className="kb-sendfile__meta">
          Files are uploaded through a terminal, and none is open. Start one, then choose the files again.
        </p>
        <Link className="kb-sendfile__btn" to="/terminals">
          Open Terminals
        </Link>
      </div>
    );
  }

  const attach = (to: string, list: File[]): void => {
    const t = terms.find((x) => x.id === to);
    const harness = t === undefined ? "" : termHarness(t);
    setSaid(null);
    void attachFiles(to, list, { harness, keepPictures: true, qc }).then(({ written }) => {
      if (written.length > 0) setSaid(writtenSentence(harness, written));
    });
  };
  const upload = (): void => {
    if (dest === null || !online) return;
    const ready = rows.filter((r) => r.status === "ready").map((r) => r.file);
    if (ready.length === 0) return;
    setSentTo(dest);
    attach(dest, ready);
  };
  const retry = (f: File): void => {
    if (sentTo === null || !online) return;
    attach(sentTo, [f]);
  };
  const remove = (f: File): void => setFiles((cur) => cur.filter((x) => x !== f));
  const doneRows = rows.filter((r) => r.status === "done" && r.result !== null);

  return (
    <div className="kb-sendfile__card" data-testid="send-file-page">
      <h2 className="kb-sendfile__h">Send {files.length === 1 ? "this file" : `these ${files.length} files`}</h2>
      <p className="kb-sendfile__meta" data-testid="send-destination">
        Destination: kept in kb through the terminal upload. A copy is also placed in the terminal's upload folder and written on its prompt.
      </p>
      <ul className="kb-sendfile__list">
        {rows.map((r) => (
          <Row key={r.key} row={r} online={online} canEdit={!locked} onRemove={() => remove(r.file)} onRetry={() => retry(r.file)} />
        ))}
      </ul>
      {!locked ? (
        <>
          <input
            ref={addInput}
            type="file"
            multiple
            className="kb-sendfile-entry__input"
            data-testid="send-add-input"
            aria-label="Add more files"
            tabIndex={-1}
            onChange={(e) => {
              const more = Array.from(e.target.files ?? []);
              e.target.value = "";
              if (more.length > 0) setFiles((cur) => [...cur, ...more]);
            }}
          />
          <button type="button" className="kb-sendfile__btn kb-sendfile__btn--quiet" data-testid="send-add" onClick={() => addInput.current?.click()}>
            Add more files
          </button>
          <label className="kb-sendfile__field">
            Send to terminal
            <select
              value={dest ?? ""}
              data-testid="send-terminal"
              onChange={(e) => setPicked(e.target.value === "" ? null : e.target.value)}
            >
              {dest === null ? <option value="">Choose a terminal</option> : null}
              {open.map((t) => (
                <option key={t.id} value={t.id}>
                  {termLabel(t)}
                </option>
              ))}
            </select>
          </label>
        </>
      ) : null}
      {!online ? (
        <p className="kb-sendfile__err" role="status" data-testid="share-state-offline">
          You are offline. Uploading resumes when the connection is back.
        </p>
      ) : null}
      {sum.partial ? (
        <p className="kb-sendfile__err" role="status" data-testid="share-state-partial">
          {sum.done} of {sum.total} sent.{" "}
          {sum.retryable > 0
            ? sum.retryable === sum.failed
              ? "Retry the failed ones or leave them out."
              : `${sum.retryable} can be retried; the other ${sum.failed - sum.retryable} cannot be sent.`
            : `The other ${sum.failed} cannot be sent.`}
        </p>
      ) : null}
      {sum.pending === 0 && sum.done === sum.total && sum.total > 0 ? (
        <p className="kb-sendfile__ok" role="status" data-testid="send-all-done">
          {sum.total === 1 ? "Sent." : `All ${sum.total} sent.`}
        </p>
      ) : null}
      {said !== null ? (
        <p className="kb-sendfile__ok" role="status" data-testid="send-written">
          {said}
        </p>
      ) : null}
      <div className="kb-sendfile__tools">
        <button
          type="button"
          className="kb-sendfile__btn kb-sendfile__btn--primary"
          data-testid="send-upload"
          disabled={!online || dest === null || sum.sendable === 0}
          onClick={upload}
        >
          {sum.pending > 0 ? "Uploading" : "Upload"}
        </button>
      </div>
      {doneRows.map((r) => (
        <div key={r.key} className="kb-sendfile__result" data-testid="send-result">
          <p className="kb-sendfile__meta">
            {displayName(r.result?.name ?? r.file.name)}: <code>{displayName(r.result?.path ?? "")}</code>
          </p>
          <SendPathMenu terms={open} path={r.result?.path ?? ""} />
        </div>
      ))}
      {sentTo !== null && doneRows.length > 0 ? (
        <Link className="kb-sendfile__btn kb-sendfile__btn--quiet" to={`/terminals/${encodeURIComponent(sentTo)}`} data-testid="send-open-files">
          Open the terminal
        </Link>
      ) : null}
    </div>
  );
}

/**
 * SHAREFILE: the share-target redirect's result, read ONCE at mount and then
 * dropped from the URL (the `?captured=` precedent), so a reload shows the
 * ordinary empty state. A refusal needs no identity; a kept list does.
 */
function SendFileContent({ admitted, search }: { admitted: boolean; search: string }): ReactElement {
  const [shared] = useState(() => parseSharedParams(search));
  useEffect(() => {
    if (shared === null) return;
    window.history.replaceState(null, "", withoutSharedParams(window.location.href));
  }, [shared]);
  if (shared?.state === "refused") return <SharedNotKept reason={shared.reason} />;
  if (!admitted) {
    return (
      <div className="kb-sendfile__card" data-testid="share-state-disabled">
        <h2 className="kb-sendfile__h">Terminals are not enabled</h2>
        <p className="kb-sendfile__meta">
          This daemon does not admit terminal access for this caller, and file upload goes through a terminal. Nothing was sent.
        </p>
      </div>
    );
  }
  if (shared?.state === "ok") return <SharedKept ids={shared.ids} of={shared.of} skipped={shared.skipped} />;
  return <SendFileBody />;
}

export default function SendFilePage(): ReactElement {
  const identity = useIdentity();
  // A new navigation (even to this same path) is a new hand-off: remount the body so it re-reads it.
  const loc = useLocation();
  if (identity === null) return <StateCard kind="loading" title="Loading" />;
  return (
    <section className="kb-sendfile" aria-label="Send files to a terminal" data-testid="send-file-root">
      <h1 className="kb-sendfile__title">Send files</h1>
      <SendFileContent key={loc.key} admitted={identity.terminal_admitted === true} search={loc.search} />
    </section>
  );
}
