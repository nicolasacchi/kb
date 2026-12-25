import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  ApiError,
  fetchEbookManifest,
  fetchEbookPreview,
  sendEbook,
} from "../api/client";
import type { EbookChapter } from "../api/generated/EbookChapter";
import type { EbookKindle } from "../api/generated/EbookKindle";
import type { EbookPlan } from "../api/generated/EbookPlan";
import type { EbookSent } from "../api/generated/EbookSent";
import { loadEbookToKindle, saveEbookToKindle } from "../api/prefs";
import { ebookDownloadUrl, triggerDownload } from "../lib/download";
import { toast } from "../lib/toast";

// The book of one document or one folder: what it will hold, then the file or
// the way to Folio. Same native <dialog> shell as RenameFolderModal.

/// What went wrong, in the server's own words when it sent some.
function reasonOf(e: unknown): string {
  if (e instanceof ApiError && e.problem?.detail) return e.problem.detail;
  return e instanceof Error ? e.message : String(e);
}

function languageName(tag: string): string {
  try {
    return new Intl.DisplayNames(["en"], { type: "language" }).of(tag) ?? tag;
  } catch {
    // The tag can come from a hand-written manifest, and a malformed one throws.
    return tag;
  }
}

function countOf(n: number, noun: string): string {
  return `${n.toLocaleString()} ${noun}${n === 1 ? "" : "s"}`;
}

type Run = { part: string | null; chapters: EbookChapter[] };

/// Neighbouring chapters of the same part, in reading order.
function runsOf(chapters: EbookChapter[]): Run[] {
  const runs: Run[] = [];
  for (const c of chapters) {
    const last = runs[runs.length - 1];
    if (last && last.part === c.part) last.chapters.push(c);
    else runs.push({ part: c.part, chapters: [c] });
  }
  return runs;
}

function folioOutcome(sent: EbookSent): string {
  switch (sent.status) {
    case "created":
      return `“${sent.title}” is new in Folio.`;
    case "updated":
      return `“${sent.title}” replaced the earlier version in Folio.`;
    case "unchanged":
      return `Nothing had changed: Folio already has this version of “${sent.title}”.`;
  }
}

function kindleOutcome(kindle: EbookKindle): string {
  const device = kindle.device ?? "your Kindle";
  switch (kindle.status) {
    case "queued":
      return `It is on its way to ${device}.`;
    case "already":
      return `It is already on ${device}.`;
    case "none":
      return "There is no Kindle to send it to.";
  }
}

export default function EbookModal({
  kb,
  target,
  onClose,
}: {
  kb: string;
  /** A document's source-relative path, or a folder's with a trailing slash. */
  target: string;
  onClose: () => void;
}) {
  const dlgRef = useRef<HTMLDialogElement | null>(null);
  const [kindle, setKindle] = useState(loadEbookToKindle);
  const [busy, setBusy] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [sent, setSent] = useState<EbookSent | null>(null);

  // No event says that a manifest changed, so every opening reads the plan anew.
  const preview = useQuery({
    queryKey: ["ebook", kb, target] as const,
    queryFn: ({ signal }) => fetchEbookPreview(kb, target, signal),
    staleTime: 0,
    gcTime: 0,
  });
  const plan = preview.data?.plan;

  useEffect(() => {
    const trigger = document.activeElement as HTMLElement | null;
    const dlg = dlgRef.current;
    if (dlg && !dlg.open) dlg.showModal();
    return () => trigger?.focus?.();
  }, []);

  useEffect(() => {
    if (preview.error) toast.err(`make an ebook failed: ${reasonOf(preview.error)}`);
  }, [preview.error]);

  const download = () => {
    triggerDownload(ebookDownloadUrl(kb, target));
    onClose();
  };

  const send = async () => {
    setBusy(true);
    setSendError(null);
    try {
      setSent(await sendEbook(kb, { target, kindle }));
    } catch (e) {
      const why = reasonOf(e);
      setSendError(why);
      toast.err(`send to Folio failed: ${why}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog
      ref={dlgRef}
      className="kb-move"
      aria-labelledby="kb-ebook-title"
      onCancel={(e) => {
        e.preventDefault();
        if (!busy) onClose();
      }}
      // A browser closes the dialog on a second Escape whatever onCancel says.
      onClose={onClose}
    >
      <header className="kb-move__head">
        <h2 id="kb-ebook-title">Make an ebook</h2>
      </header>
      {sent ? (
        <>
          <div className="kb-move__body kb-ebook" role="status">
            <p className="kb-ebook__sent">{folioOutcome(sent)}</p>
            {sent.kindle && <p>{kindleOutcome(sent.kindle)}</p>}
          </div>
          <footer className="kb-move__foot kb-ebook__foot">
            {/* The button that had the focus is gone, so this one takes it. */}
            <button
              key="close"
              type="button"
              className="kb-move__btn"
              onClick={onClose}
              autoFocus
            >
              Close
            </button>
            <a
              className="kb-move__btn kb-move__btn--primary kb-ebook__open"
              href={sent.url}
              target="_blank"
              rel="noopener noreferrer"
            >
              Open in Folio
            </a>
          </footer>
        </>
      ) : (
        <>
          <div className="kb-move__body kb-ebook" aria-busy={preview.isFetching}>
            {plan ? (
              <PlanView kb={kb} target={target} plan={plan} />
            ) : preview.error ? (
              <p className="kb-ebook__refusal" role="alert">
                {reasonOf(preview.error)}
              </p>
            ) : (
              <p>Reading the documents…</p>
            )}
            {sendError && (
              <p className="kb-ebook__refusal" role="alert">
                {sendError}
              </p>
            )}
          </div>
          <footer className="kb-move__foot kb-ebook__foot">
            {preview.data?.folio && (
              <label className="kb-ebook__kindle">
                <input
                  type="checkbox"
                  checked={kindle}
                  disabled={busy}
                  onChange={(e) => {
                    setKindle(e.target.checked);
                    saveEbookToKindle(e.target.checked);
                  }}
                />
                and to my Kindle
              </label>
            )}
            <button
              type="button"
              className="kb-move__btn"
              onClick={onClose}
              disabled={busy}
            >
              Cancel
            </button>
            {preview.error ? (
              <button
                type="button"
                className="kb-move__btn"
                onClick={() => void preview.refetch()}
              >
                Check again
              </button>
            ) : (
              <button
                type="button"
                className={`kb-move__btn${preview.data?.folio ? "" : " kb-move__btn--primary"}`}
                onClick={download}
                disabled={!plan || busy}
              >
                Download EPUB
              </button>
            )}
            {preview.data?.folio && (
              <button
                type="button"
                className="kb-move__btn kb-move__btn--primary"
                onClick={() => void send()}
                disabled={busy}
              >
                {busy ? "Sending…" : "Send to Folio"}
              </button>
            )}
          </footer>
        </>
      )}
    </dialog>
  );
}

function PlanView({
  kb,
  target,
  plan,
}: {
  kb: string;
  target: string;
  plan: EbookPlan;
}) {
  const facts = [
    countOf(plan.chapters.length, "chapter"),
    countOf(plan.words, "word"),
    languageName(plan.language),
  ];
  const settings = target.endsWith("/") ? "title, order or cover" : "title or cover";
  return (
    <>
      <p className="kb-ebook__title">{plan.title}</p>
      {plan.author ? (
        <p className="kb-ebook__author">{plan.author}</p>
      ) : (
        <p className="kb-ebook__quiet">no author named</p>
      )}
      <p className="kb-ebook__facts">{facts.join(" · ")}</p>
      <div
        className="kb-ebook__chapters"
        role="region"
        aria-label="chapters"
        tabIndex={0}
      >
        {runsOf(plan.chapters).map((run, i) => (
          <section key={i}>
            {run.part && <h3 className="kb-ebook__part">{run.part}</h3>}
            <ol>
              {run.chapters.map((c, j) => (
                <li key={j} title={c.path}>
                  <span>{c.title}</span>
                  <span className="kb-ebook__words">{c.words.toLocaleString()}</span>
                </li>
              ))}
            </ol>
          </section>
        ))}
      </div>
      {plan.notes.length > 0 && (
        <ul className="kb-ebook__notes" aria-label="notes">
          {plan.notes.map((n, i) => (
            <li key={i}>{n}</li>
          ))}
        </ul>
      )}
      <p className="kb-ebook__quiet">
        {plan.manifest ? (
          <>
            To change the {settings}, edit <code>{plan.manifest}</code>.
          </>
        ) : (
          <>
            To change the {settings}, create <code>{plan.manifest_path}</code>.
          </>
        )}{" "}
        <CopyManifest kb={kb} target={target} />
      </p>
    </>
  );
}

function CopyManifest({ kb, target }: { kb: string; target: string }) {
  const [state, setState] = useState<"idle" | "busy" | "ok">("idle");

  useEffect(() => {
    if (state !== "ok") return;
    const t = setTimeout(() => setState("idle"), 1500);
    return () => clearTimeout(t);
  }, [state]);

  const copy = async () => {
    setState("busy");
    try {
      await navigator.clipboard.writeText(await fetchEbookManifest(kb, target));
      setState("ok");
    } catch (e) {
      toast.err(`copy the manifest failed: ${reasonOf(e)}`);
      setState("idle");
    }
  };

  return (
    <button
      type="button"
      className="kb-ebook__copy"
      onClick={() => void copy()}
      disabled={state === "busy"}
    >
      {state === "ok" ? "Copied" : "Copy a starter manifest"}
    </button>
  );
}
