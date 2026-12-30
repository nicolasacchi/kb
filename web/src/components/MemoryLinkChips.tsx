import { useEffect, useMemo, useRef, useState } from "react";
import {
  fetchKbs,
  setMemoryLinks,
  type KbSummary,
  type RecallHit,
} from "../api/client";
import { onlyDocumentCorpora } from "../lib/corpora";
import { Icon } from "@kb/ui/icons";

/// L9 — chip strip + popover editor for one memory's link set.
///
/// Renders a ★ pill when the memory is `global`, and one chip per
/// linked kb. Clicking the cell opens a popover with:
///  - a "Global" toggle (★)
///  - one checkbox per document corpus in the daemon
///  - Save / Cancel buttons
///
/// `onChanged` is fired after a successful PUT so the parent can clear
/// any optimistic state; the SSE subscription on `useMemories` will
/// also refresh the list independently.
export default function MemoryLinkChips({
  hit,
  onChanged,
  tabIndex,
}: {
  hit: RecallHit;
  onChanged?: () => void;
  tabIndex?: number;
}) {
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [draftGlobal, setDraftGlobal] = useState(!!hit.global);
  const [draftLinks, setDraftLinks] = useState<string[]>(hit.linked_kbs ?? []);
  const [kbs, setKbs] = useState<KbSummary[] | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  // Closed from the keyboard or by a button of its own, the editor hands the
  // focus back to the chips; a click elsewhere keeps the focus where it went.
  const close = () => {
    setOpen(false);
    triggerRef.current?.focus();
  };

  // Reset draft to the hit's actual state whenever the popover opens
  // (a stale draft after an external SSE refresh would clobber).
  useEffect(() => {
    if (!open) return;
    setDraftGlobal(!!hit.global);
    setDraftLinks(hit.linked_kbs ?? []);
    setErr(null);
  }, [open, hit.global, hit.linked_kbs]);

  // Lazy-fetch the kb list the first time the popover opens. Memoised
  // — the daemon's kb set is stable within a session, so one fetch per
  // mount of this component is fine.
  useEffect(() => {
    if (!open || kbs !== null) return;
    let cancelled = false;
    fetchKbs()
      .then((arr) => {
        if (!cancelled) setKbs(arr);
      })
      .catch((e) => {
        if (!cancelled) setErr(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [open, kbs]);

  // Click-outside dismiss. Capture-phase so a click on an outside
  // button still closes us before its onClick fires.
  useEffect(() => {
    if (!open) return;
    const onDoc = (e: MouseEvent) => {
      const el = rootRef.current;
      if (el && !el.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", onDoc, true);
    return () => document.removeEventListener("mousedown", onDoc, true);
  }, [open]);

  // Document corpora only: linking to another memory corpus doesn't make
  // sense (and the recall fan-out already covers memory corpora). A corpus the
  // memory is linked to already is listed whatever it holds, or nobody could
  // take that link away.
  const targetKbs = useMemo(() => {
    const documents = new Set(onlyDocumentCorpora(kbs ?? []).map((k) => k.name));
    return (kbs ?? []).filter((k) => documents.has(k.name) || (hit.linked_kbs ?? []).includes(k.name));
  }, [kbs, hit.linked_kbs]);

  const toggle = (name: string) => {
    setDraftLinks((prev) =>
      prev.includes(name) ? prev.filter((x) => x !== name) : [...prev, name],
    );
  };

  const save = async () => {
    setBusy(true);
    setErr(null);
    try {
      await setMemoryLinks(hit.kb, hit.id, {
        global: draftGlobal,
        linked_kbs: draftLinks,
      });
      close();
      onChanged?.();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const chipCount = (hit.linked_kbs?.length ?? 0) + (hit.global ? 1 : 0);

  return (
    <div className="kb-mem__links" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        className="kb-mem__links-trigger"
        tabIndex={tabIndex}
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        aria-haspopup="dialog"
        title="edit kb links"
      >
        {chipCount === 0 ? (
          <span
            className="kb-mem__chip kb-mem__chip--empty"
            title="Not linked to any kb and not global"
          >
            no kb links
          </span>
        ) : (
          <>
            {hit.global && (
              <span
                className="kb-mem__chip kb-mem__chip--global"
                title="visible to every kb"
              >
                <Icon.Star aria-hidden="true" />
                global
              </span>
            )}
            {(hit.linked_kbs ?? []).slice(0, 3).map((k) => (
              <span key={k} className="kb-mem__chip" title={k}>
                {k}
              </span>
            ))}
            {(hit.linked_kbs?.length ?? 0) > 3 && (
              <span className="kb-mem__chip kb-mem__chip--more">
                +{(hit.linked_kbs?.length ?? 0) - 3}
              </span>
            )}
          </>
        )}
      </button>

      {open && (
        <div
          className="kb-mem__links-pop"
          role="dialog"
          aria-label={`edit links for ${hit.title}`}
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            e.stopPropagation();
            close();
          }}
        >
          <label className="kb-mem__links-row">
            <input
              type="checkbox"
              autoFocus
              checked={draftGlobal}
              onChange={(e) => setDraftGlobal(e.target.checked)}
            />
            <span className="kb-mem__chip kb-mem__chip--global">
              <Icon.Star aria-hidden="true" />
            </span>
            <span>Global — recallable from every kb</span>
          </label>
          <div className="kb-mem__links-sep" />
          {kbs === null ? (
            <div className="kb-mem__links-loading">loading kbs…</div>
          ) : targetKbs.length === 0 ? (
            <div className="kb-mem__links-empty">
              No document corpus configured.
            </div>
          ) : (
            <div className="kb-mem__links-list">
              {targetKbs.map((k) => (
                <label key={k.name} className="kb-mem__links-row">
                  <input
                    type="checkbox"
                    checked={draftLinks.includes(k.name)}
                    onChange={() => toggle(k.name)}
                  />
                  <span className="kb-mem__chip">{k.name}</span>
                </label>
              ))}
            </div>
          )}
          {err && (
            <div className="kb-mem__links-err" role="alert">
              {err}
            </div>
          )}
          <div className="kb-mem__links-actions">
            <button
              type="button"
              onClick={close}
              disabled={busy}
            >
              cancel
            </button>
            <button
              type="button"
              className="is-primary"
              onClick={save}
              disabled={busy}
            >
              {busy ? "saving…" : "save"}
            </button>
          </div>
        </div>
      )}
    </div>
  );
}
