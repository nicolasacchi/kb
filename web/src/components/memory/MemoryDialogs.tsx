// The two small windows behind a memory's "...": who gets it, and how important it is.

import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchMemoryLinks, setMemoryLinks, type RecallHit } from "../../api/client";
import { useKbs } from "../../hooks/useKbs";
import { onlyDocumentCorpora } from "../../lib/corpora";
import { projectName } from "../../lib/memoryWords";

function Shell({
  title,
  name,
  testId,
  busy = false,
  canSave = true,
  error,
  onSave,
  onClose,
  children,
}: {
  title: string;
  /** Whose window it is: the title of the memory. */
  name: string;
  testId: string;
  busy?: boolean;
  canSave?: boolean;
  error?: string | null;
  onSave: () => void;
  onClose: () => void;
  children: ReactNode;
}) {
  const ref = useRef<HTMLDialogElement | null>(null);
  const titleId = useId();
  useEffect(() => {
    const dlg = ref.current;
    if (dlg && !dlg.open) dlg.showModal();
  }, []);
  return (
    <dialog
      ref={ref}
      className="kb-memdlg"
      data-testid={testId}
      aria-labelledby={titleId}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
    >
      <h2 id={titleId}>{title}</h2>
      <p className="kb-memdlg__name">{name}</p>
      {children}
      {error && (
        <p className="kb-memdlg__error" role="alert">
          {error}
        </p>
      )}
      <div className="kb-memdlg__acts">
        <button type="button" className="kb-memchk__no" onClick={onClose} disabled={busy}>
          Cancel
        </button>
        <button type="button" className="kb-memchk__yes" onClick={onSave} disabled={busy || !canSave}>
          {busy ? "Saving\u2026" : "Save"}
        </button>
      </div>
    </dialog>
  );
}

/** The link set of one memory in plain words: every project, or only the ones that are ticked. */
export function MemoryLinksDialog({
  hit,
  onChanged,
  onClose,
}: {
  hit: RecallHit;
  onChanged: () => void;
  onClose: () => void;
}) {
  // Read when the window opens, not taken from the row: the memories of one session come without their links, and
  // "Save" would then give one of them to everybody.
  const read = useQuery({
    queryKey: ["memories", "links", hit.kb, hit.id],
    queryFn: ({ signal }) => fetchMemoryLinks(hit.kb, hit.id, signal),
    staleTime: 0,
    gcTime: 0,
  });
  const stored = read.data;
  const linked = useMemo(() => stored?.linked_kbs ?? [], [stored]);
  const [draft, setDraft] = useState<{ every: boolean; names: string[] } | null>(null);
  // Without a link it is for every project, the same as with the global one.
  const { every, names } = draft ?? { every: !!stored?.global || linked.length === 0, names: linked };
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { data: kbs } = useKbs();
  // Corpora of documents only: a link to another memory corpus says nothing. One the memory is linked to already is
  // listed whatever it holds, or nobody could take that link away.
  const offered = useMemo(() => {
    const documents = new Set(onlyDocumentCorpora(kbs ?? []).map((k) => k.name));
    return (kbs ?? []).map((k) => k.name).filter((name) => documents.has(name) || linked.includes(name));
  }, [kbs, linked]);
  // A link to a corpus that is gone cannot be seen here, and the daemon refuses it: it is left out.
  const ticked = names.filter((name) => offered.includes(name));
  const own = kbs?.find((k) => k.name === hit.kb)?.memory_scope === "project";
  const group = useId();

  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await setMemoryLinks(hit.kb, hit.id, every ? { global: true, linked_kbs: [] } : { global: false, linked_kbs: ticked });
      onChanged();
      onClose();
    } catch (e) {
      setError(`This was not saved: ${e instanceof Error ? e.message : String(e)}`);
      setBusy(false);
    }
  };

  return (
    <Shell
      title="Who gets it"
      name={hit.title}
      testId="memory-links-dialog"
      busy={busy}
      canSave={!!stored && (every || ticked.length > 0)}
      error={error ?? (read.isError ? `Who gets it could not be read: ${String(read.error)}` : null)}
      onSave={() => void save()}
      onClose={onClose}
    >
      {own && (
        <p className="kb-memdlg__hint">
          It lies in {hit.kb}, so only agents of {projectName(hit.kb)} can get it.
        </p>
      )}
      {read.isPending && <p className="kb-memdlg__hint">Loading…</p>}
      <label className="kb-memdlg__row">
        <input
          type="radio"
          name={group}
          disabled={!stored}
          checked={!!stored && every}
          onChange={() => setDraft({ every: true, names })}
        />
        Every project
      </label>
      {stored && kbs && every && !own && (
        <p className="kb-memdlg__hint">
          Agents get it when its tags fit their project or the question. To offer it always, pin it.
        </p>
      )}
      <label className="kb-memdlg__row">
        <input
          type="radio"
          name={group}
          disabled={!stored}
          checked={!!stored && !every}
          onChange={() => setDraft({ every: false, names })}
        />
        Only these projects
      </label>
      {!every && (
        <div className="kb-memdlg__list" role="group" aria-label="projects">
          {!kbs && <p className="kb-memdlg__hint">Loading the projects…</p>}
          {kbs && offered.length === 0 && <p className="kb-memdlg__hint">There is no document corpus to choose.</p>}
          {offered.map((name) => (
            <label key={name} className="kb-memdlg__row">
              <input
                type="checkbox"
                checked={names.includes(name)}
                onChange={() =>
                  setDraft({
                    every,
                    names: names.includes(name) ? names.filter((x) => x !== name) : [...names, name],
                  })
                }
              />
              {name}
            </label>
          ))}
        </div>
      )}
    </Shell>
  );
}

/** A memory's salience. The page says "importance". */
export function MemoryImportanceDialog({
  hit,
  value,
  onSave,
  onClose,
}: {
  hit: RecallHit;
  value: number;
  onSave: (next: number) => void;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState(value);
  return (
    <Shell
      title="Importance"
      name={hit.title}
      testId="memory-importance-dialog"
      onClose={onClose}
      onSave={() => {
        if (draft !== value) onSave(draft);
        onClose();
      }}
    >
      <p className="kb-memdlg__hint">Agents get the more important memories first. A very low one is left out.</p>
      <label className="kb-memdlg__range">
        <input
          type="range"
          min={0}
          max={1}
          step={0.05}
          value={draft}
          aria-label="importance, 0 to 1"
          data-testid="memory-importance-input"
          onChange={(e) => setDraft(Math.round(Number(e.target.value) * 100) / 100)}
        />
        <output>{draft.toFixed(2)}</output>
      </label>
    </Shell>
  );
}
