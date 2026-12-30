import { useEffect, useRef, useState } from "react";
import { updateArtifactMeta, type DocSummary } from "../api/client";
import { tagsFor } from "../lib/derive";
import { toast } from "../lib/toast";

export type MetaPatch = { tags?: string[]; kb_category?: string | null };

export type MetaEdit = {
  addTag: (slug: string) => void;
  removeTag: (tag: string) => void;
  saveCategory: (next: string) => void;
  tagBusy: boolean;
  catBusy: boolean;
  /** Why the last save of the open document failed; null once another one is made. */
  error: string | null;
  /** Goes up when a category was refused: the field then shows the old one again. */
  catRefused: number;
};

/// Saves the open document's tags and category into its source file. It is
/// asked in the panel's shell and not in a tab, so that a save that fails, or an
/// Undo, still works after the reader went to another tab.
///
/// Every change is shown at once (`onMetaChange` puts it into the route's
/// `doc`), then the daemon's own values take its place, or the old ones when
/// it refused.
export function useMetaEdit(
  kb: string,
  doc: DocSummary,
  onMetaChange?: (patch: MetaPatch) => void,
): MetaEdit {
  const shown = useRef(doc);
  shown.current = doc;
  const [tagBusy, setTagBusy] = useState(false);
  const [catBusy, setCatBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [catRefused, setCatRefused] = useState(0);
  useEffect(() => setError(null), [kb, doc.id]);

  const failed = (e: unknown) => {
    if (shown.current.id === doc.id) setError(e instanceof Error ? e.message : String(e));
    else toast.err(`could not save the change to ${doc.title}`);
  };

  const saveTags = (next: string[], prev: string[], onSaved?: (effective: string[]) => void) => {
    setError(null);
    setTagBusy(true);
    onMetaChange?.({ tags: next });
    updateArtifactMeta(kb, doc.id, { tags: next })
      .then((res) => {
        onMetaChange?.({ tags: res.tags, kb_category: res.kb_category });
        onSaved?.(res.tags);
      })
      .catch((e: unknown) => {
        onMetaChange?.({ tags: prev });
        failed(e);
      })
      .finally(() => setTagBusy(false));
  };

  const tags = tagsFor(doc);
  return {
    tagBusy,
    catBusy,
    error,
    catRefused,
    addTag: (slug) => {
      if (slug && !tags.includes(slug)) saveTags([...tags, slug], tags);
    },
    removeTag: (t) => {
      if (tagBusy) return;
      // The click writes the file, so it can be taken back for a moment: the
      // old set, or the one tag beside whatever was changed since.
      saveTags(
        tags.filter((x) => x !== t),
        tags,
        (effective) =>
          toast.info(`tag ${t} removed`, {
            label: "Undo",
            onClick: () => {
              const left = tagsFor({ ...doc, tags: effective });
              const now = shown.current.id === doc.id ? tagsFor(shown.current) : left;
              if (now.join("\n") === left.join("\n")) saveTags(tags, now);
              else if (!now.includes(t)) saveTags([...now, t], now);
            },
          }),
      );
    },
    saveCategory: (value) => {
      const next = value.trim();
      const before = doc.kb_category ?? null;
      if (next === (before ?? "").trim()) return;
      setError(null);
      setCatBusy(true);
      onMetaChange?.({ kb_category: next || null });
      updateArtifactMeta(kb, doc.id, { category: next })
        .then((res) => onMetaChange?.({ tags: res.tags, kb_category: res.kb_category }))
        .catch((e: unknown) => {
          onMetaChange?.({ kb_category: before });
          setCatRefused((n) => n + 1);
          failed(e);
        })
        .finally(() => setCatBusy(false));
    },
  };
}
