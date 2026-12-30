// KEEPPLANS: the Markdown and HTML files a session made that are in no corpus,
// on its page under Documents. The list is what the capture says, so it never
// claims that a file is still there; the keep door looks, on a press.
import { useState } from "react";
import { Link } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { keepLeft, keepLeftWords } from "../../api/keepLeft";
import type { KeptCopy } from "../../api/generated/KeptCopy";
import type { LeftItem } from "../../api/generated/LeftItem";
import type { SessionCard } from "../../api/sessions";
import { useIdentity } from "../../hooks/useArtifactHost";
import { SESSION_CARD_KEY } from "../../hooks/useSessionCard";
import { artifactHref } from "../../lib/artifactHref";
import { compactDate } from "../../lib/time";

/** This many are drawn; the others wait behind one line. */
const SHOWN = 3;

function withKept(card: SessionCard, path: string, kept: KeptCopy): SessionCard {
  const left = card.files.left?.map((f) => (f.path === path ? { ...f, kept } : f));
  return { ...card, files: { ...card.files, left } };
}

function LeftRow({ sid, item, canKeep }: { sid: string; item: LeftItem; canKeep: boolean }) {
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const { path, at, kept } = item;

  const keep = async () => {
    setBusy(true);
    setProblem(null);
    try {
      const copy = await keepLeft(sid, path);
      client.setQueryData<SessionCard>(SESSION_CARD_KEY(sid), (card) => card && withKept(card, path, copy));
    } catch (e) {
      setProblem(keepLeftWords(e));
    } finally {
      setBusy(false);
    }
  };

  const verb = kept ? "Keep again" : "Keep in kb";
  return (
    <li className="kb-sp__left-row" data-testid="session-left-row">
      <span className="kb-sp__left-what">
        <code>{path}</code>
        {at != null && <span className="kb-sp__meta"> {compactDate(at)}</span>}
        {kept && (
          <span className="kb-sp__left-note">
            <Link to={artifactHref(kept.kb, kept.source_relative)}>Kept in kb</Link>
            <span>, {compactDate(kept.at)}. The file in the folder may have changed since.</span>
          </span>
        )}
        {problem && (
          <span className="kb-sp__left-note" role="alert">
            {problem}
          </span>
        )}
      </span>
      {canKeep && (
        <button
          type="button"
          className="kb-sp__more kb-sp__left-keep"
          aria-label={`${verb}: ${path}`}
          aria-busy={busy}
          disabled={busy}
          onClick={() => void keep()}
        >
          {verb}
        </button>
      )}
    </li>
  );
}

export function LeftInFolder({ sid, items, total }: { sid: string; items: LeftItem[]; total: number }) {
  const identity = useIdentity();
  if (items.length === 0) return null;
  const admitted = identity?.terminal_admitted === true;
  // `null` = no files corpus; absent = not known (yet).
  const place = identity?.terminal?.files;
  const rows = (some: LeftItem[]) => (
    <ul className="kb-sp__list kb-sp__docs kb-sp__left">
      {some.map((item) => (
        <LeftRow key={item.path} sid={sid} item={item} canKeep={admitted && place != null} />
      ))}
    </ul>
  );
  const more = items.slice(SHOWN);
  return (
    <div data-testid="session-left">
      <h3 className="kb-sp__left-title">Left in the folder</h3>
      <p className="kb-sp__total">
        This session made {total === 1 ? "this file" : "these files"} outside kb.
        {admitted && place === null && " kb has no place for files yet, so they cannot be kept."}
      </p>
      {rows(items.slice(0, SHOWN))}
      {more.length > 0 && (
        <details className="kb-sp__files-fold">
          <summary>{more.length} more</summary>
          {rows(more)}
          {total > items.length && (
            <p className="kb-sp__caption">
              showing {items.length} of {total}
            </p>
          )}
        </details>
      )}
    </div>
  );
}
