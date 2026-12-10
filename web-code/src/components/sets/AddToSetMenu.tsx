import { useState } from "react";
import type { SetSpanInput } from "../../api/client";
import { useAppendSetSpan, useCreateSet, useSets } from "../../hooks/useSets";
import { setUrl } from "../../lib/setsUrl";
import { toast } from "../../lib/toast";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "../iconSet";

export interface AddToSetMenuProps {
  repo: string;
  /// The FOCUSED pane's currently-open file — this menu only ever mounts
  /// while one is open (`Reader.tsx`'s own gate).
  path: string;
  /// Returns the FOCUSED pane's current selection lines (`start === end`
  /// for a plain cursor, never a drag-selected range) — read ONCE at click
  /// time, mirroring `Reader.tsx`'s own `capturePeekAnchor` idiom for
  /// grabbing a live CM6 fact off a ref rather than re-rendering on every
  /// keystroke for a menu that isn't even open most of the time.
  getSelection: () => { start: number; end: number } | null;
  /// PH2CREADA — `"row"` draws the trigger as a More-sheet row ("Add to set",
  /// plus icon, 48 px) and keeps the same popover, hooks and handlers. Absent:
  /// the toolbar button, byte-identical to before.
  variant?: "row";
  /// Called after a set was appended to or created (the More sheet closes).
  onDone?: () => void;
}

function currentSpanInput(path: string, getSelection: () => { start: number; end: number } | null): SetSpanInput {
  const sel = getSelection();
  if (sel && sel.start !== sel.end) {
    return { path, line_start: sel.start, line_end: sel.end };
  }
  return { path };
}

/// Phase E4 — the reader's "+ Set" capture affordance: a small menu (mirrors
/// `RefPicker.tsx`'s own trigger-button + `<ul role="listbox">` shape) that
/// either appends the open file (or its current selection, when one exists)
/// to an EXISTING reading set, or creates a brand-new one carrying that
/// first span. Never navigates on its own — a toast (with a link to the
/// set) confirms the capture, so the operator stays put in the reader.
export default function AddToSetMenu({ repo, path, getSelection, variant, onDone }: AddToSetMenuProps) {
  const [open, setOpen] = useState(false);
  const [newName, setNewName] = useState("");
  const sets = useSets(repo);
  const createSet = useCreateSet(repo);
  const appendSpan = useAppendSetSpan(repo);

  async function addTo(setId: string, setName: string) {
    setOpen(false);
    try {
      await appendSpan.mutateAsync({ id: setId, input: currentSpanInput(path, getSelection) });
      toast.ok(`Added to "${setName}"`, { to: setUrl(repo, setId), label: "View set" });
      onDone?.();
    } catch (e) {
      toast.err(`couldn't add to set: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  async function createAndAdd() {
    const name = newName.trim();
    if (!name) return;
    setOpen(false);
    try {
      const created = await createSet.mutateAsync({
        repo,
        name,
        spans: [currentSpanInput(path, getSelection)],
      });
      setNewName("");
      toast.ok(`Created "${created.name}"`, { to: setUrl(repo, created.id), label: "View set" });
      onDone?.();
    } catch (e) {
      toast.err(`couldn't create set: ${e instanceof Error ? e.message : String(e)}`);
    }
  }

  const list = sets.data?.sets ?? [];

  return (
    <div className={variant === "row" ? "kbc-addset kbc-addset--row" : "kbc-addset"}>
      <button
        type="button"
        className={variant === "row" ? "kbc-addset__trigger kb-more__row" : "kbc-addset__trigger"}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
        title="Add this file (or the current selection) to a reading set"
        data-kbc-addset-trigger
      >
        {variant === "row" ? (
          <>
            <span className="kb-more__ico" aria-hidden="true">
              <Icon.Plus />
            </span>
            <span className="kb-more__txt">
              <span className="kb-more__label">Add to set</span>
            </span>
          </>
        ) : (
          "+ Set"
        )}
      </button>
      {open && (
        <div className="kbc-addset__menu" role="menu" data-kbc-addset-menu>
          {sets.isLoading ? (
            <StateCard size="inline" kind="loading" title="Loading sets…" />
          ) : list.length === 0 ? (
            <div className="kbc-addset__hint">No sets yet.</div>
          ) : (
            <ul className="kbc-addset__list">
              {list.map((s) => (
                <li key={s.id}>
                  <button
                    type="button"
                    className="kbc-addset__item"
                    onClick={() => void addTo(s.id, s.name)}
                    data-kbc-addset-item={s.id}
                  >
                    {s.name}
                  </button>
                </li>
              ))}
            </ul>
          )}
          <form
            className="kbc-addset__new"
            onSubmit={(e) => {
              e.preventDefault();
              void createAndAdd();
            }}
          >
            <input
              type="text"
              className="kbc-addset__new-input"
              placeholder="New set name"
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              aria-label="new set name"
              data-kbc-addset-new-input
            />
            <button
              type="submit"
              className="kbc-addset__create"
              disabled={!newName.trim()}
              data-kbc-addset-create
            >
              Create
            </button>
          </form>
        </div>
      )}
    </div>
  );
}
