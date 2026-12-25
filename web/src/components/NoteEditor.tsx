import { useCallback, useEffect, useRef, useState } from "react";
import { useNote } from "../hooks/useNotes";
import MarkdownEditor from "./LazyMarkdownEditor";
import NoteMarkdown from "./NoteMarkdown";
import BacklinksSection from "./BacklinksSection";
import { useConfirm } from "./ConfirmProvider";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { MoreSheet } from "@kb/ui/MoreSheet";
import { useIsMobile } from "../hooks/useIsMobile";
import { clearDraft, readDraft, writeDraft } from "../lib/drafts";
import type { CodeDoor } from "../lib/codeDoors";

// N-track — full interactive view + inline editor for one note. Renders the
// body with clickable checkboxes (toggling persists), a quick "add task"
// input, and an Edit mode (title + Markdown body via MarkdownEditor, whose
// Preview shows the rendered checklist). Used by the /notes rail, the
// contextual gallery panel, and the Detail view (native note render).

type Props = {
  kb: string;
  id: string;
  /// Called after a successful delete so the parent can clear its selection.
  onDeleted?: () => void;
  /// OL IDEA6 - citation doors for the READ-ONLY render only (not the edit
  /// preview, not the /notes rail): matched inline `code` becomes a link into
  /// kb-code. Absent everywhere but the Detail view's native note path.
  codeDoors?: readonly CodeDoor[];
  /// The note was just made: open it in the editor, the title selected.
  startEditing?: boolean;
};

const DRAFT_SLOT = "note-edit";
const DRAFT_EVERY_MS = 400;

/// What was typed and not saved, kept in the browser until it is saved or
/// discarded. `base` is the body the edit began from.
type NoteDraft = { title: string; body: string; base: string };

function readNoteDraft(kb: string, id: string): NoteDraft | null {
  try {
    const d = JSON.parse(readDraft(kb, id, DRAFT_SLOT) || "null") as Partial<NoteDraft> | null;
    if (typeof d?.title !== "string" || typeof d.body !== "string") return null;
    return { title: d.title, body: d.body, base: d.base ?? "" };
  } catch {
    return null;
  }
}

function progressText(done: number, total: number): string {
  return total > 0 ? `${done}/${total}` : "";
}

export default function NoteEditor({ kb, id, onDeleted, codeDoors, startEditing = false }: Props) {
  const { note, loading, error, setDirty, save, toggleTask, appendTask, remove } =
    useNote(kb, id);
  const [editing, setEditing] = useState(false);
  const [draftBody, setDraftBody] = useState("");
  const [draftTitle, setDraftTitle] = useState("");
  const [newTask, setNewTask] = useState("");
  const [busy, setBusy] = useState(false);
  const [actionErr, setActionErr] = useState<string | null>(null);
  const confirm = useConfirm();
  // PH2-TRIAGE-A - phone: Edit / Save / Cancel are Pen, Check and X; Delete moves into a More sheet.
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  // Set when the editor opened with text kept from an earlier visit.
  const [restored, setRestored] = useState<"same" | "changed" | null>(null);

  const baseRef = useRef("");
  const pendingRef = useRef<NoteDraft | null>(null);
  const timerRef = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const flushDraft = useCallback(() => {
    clearTimeout(timerRef.current);
    timerRef.current = undefined;
    if (pendingRef.current) writeDraft(kb, id, DRAFT_SLOT, JSON.stringify(pendingRef.current));
    pendingRef.current = null;
  }, [kb, id]);
  const dropDraft = () => {
    pendingRef.current = null;
    flushDraft();
    clearDraft(kb, id, DRAFT_SLOT);
    setRestored(null);
  };
  // Another note, another page, a reload: the last keys are written first.
  useEffect(() => {
    window.addEventListener("pagehide", flushDraft);
    return () => {
      window.removeEventListener("pagehide", flushDraft);
      flushDraft();
    };
  }, [flushDraft]);

  // Leaving edit mode (or switching notes) clears the dirty guard.
  useEffect(() => {
    setEditing(false);
    setDirty(false);
    setRestored(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [kb, id]);

  // Once per note, when it is there: text that was never saved comes back in
  // the editor, and a note just made opens in it.
  const loaded = note !== null;
  useEffect(() => {
    if (!note) return;
    const kept = readNoteDraft(kb, id);
    const unsaved = kept && (kept.title !== note.title || kept.body !== note.body_md) ? kept : null;
    if (kept && !unsaved) clearDraft(kb, id, DRAFT_SLOT);
    if (!unsaved && !startEditing) return;
    setDraftTitle(unsaved ? unsaved.title : note.title);
    setDraftBody(unsaved ? unsaved.body : note.body_md);
    baseRef.current = unsaved ? unsaved.base : note.body_md;
    setRestored(unsaved ? (unsaved.base === note.body_md ? "same" : "changed") : null);
    setEditing(true);
    setDirty(true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [kb, id, loaded]);

  if (loading)
    return (
      <div className="kb-note">
        <LoadingRows rows={6} rowHeight="26px" label="Loading the note" />
      </div>
    );
  if (error) return <div className="kb-note__empty">note failed: {error}</div>;
  if (!note) return <div className="kb-note__empty">note not found</div>;

  const startEdit = () => {
    setDraftTitle(note.title);
    setDraftBody(note.body_md);
    baseRef.current = note.body_md;
    setEditing(true);
    setDirty(true);
    setActionErr(null);
  };

  const onType = (title: string, body: string) => {
    setDraftTitle(title);
    setDraftBody(body);
    pendingRef.current = { title, body, base: baseRef.current };
    timerRef.current ??= setTimeout(flushDraft, DRAFT_EVERY_MS);
  };

  const cancelEdit = async () => {
    if (draftTitle !== note.title || draftBody !== note.body_md) {
      const ok = await confirm({
        title: "Discard your changes?",
        body: "What you typed since the last save is lost.",
        confirmLabel: "Discard",
      });
      if (!ok) return;
    }
    dropDraft();
    setEditing(false);
    setDirty(false);
  };

  const onSave = async () => {
    setBusy(true);
    setActionErr(null);
    try {
      await save({ title: draftTitle, body_md: draftBody });
      dropDraft();
      setEditing(false);
      setDirty(false);
    } catch (e) {
      setActionErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const onToggle = (index: number, on: boolean) => {
    toggleTask(index, on).catch((e) => setActionErr(String(e)));
  };

  const onAddTask = async () => {
    const text = newTask.trim();
    if (!text) return;
    setBusy(true);
    try {
      await appendTask(text);
      setNewTask("");
    } catch (e) {
      setActionErr(String(e));
    } finally {
      setBusy(false);
    }
  };

  const onDelete = async () => {
    const ok = await confirm({
      title: "Delete this note?",
      body: `Delete note “${note.title}”? This removes the file and can't be undone.`,
      confirmLabel: "Delete note",
    });
    if (!ok) return;
    setBusy(true);
    try {
      await remove();
      dropDraft();
      onDeleted?.();
    } catch (e) {
      setActionErr(String(e));
      setBusy(false);
    }
  };

  const prog = progressText(note.task_done, note.task_total);

  return (
    <div className="kb-note" data-note-id={note.id}>
      <header className="kb-note__head">
        {editing ? (
          <input
            className="kb-note__title-input"
            value={draftTitle}
            autoFocus={startEditing && !restored}
            onFocus={(e) => {
              if (startEditing && draftTitle === note.title) e.currentTarget.select();
            }}
            onChange={(e) => onType(e.target.value, draftBody)}
            aria-label="note title"
            placeholder="Untitled note"
          />
        ) : (
          <h2 className="kb-note__title">
            {note.is_notepad && (
              <span className="kb-note__pin" title="scope notepad">
                <Icon.Pin aria-hidden="true" />
              </span>
            )}
            {note.title}
          </h2>
        )}
        <div className="kb-note__meta">
          {note.status && <span className="kb-note__status">{note.status}</span>}
          {note.comment_count > 0 && (
            <span
              className="kb-note__comments"
              title="comment threads — open via “View rendered” or `kb comments`"
            >
              <Icon.Comment aria-hidden="true" /> {note.comment_count}
            </span>
          )}
          {prog && (
            <span
              className="kb-note__progress"
              data-done={note.task_done}
              data-total={note.task_total}
              role="progressbar"
              aria-valuenow={note.task_done}
              aria-valuemax={note.task_total}
              aria-valuetext={`${prog} tasks done`}
            >
              <span
                className="kb-note__progress-fill"
                style={{
                  width: `${note.task_total > 0 ? (100 * note.task_done) / note.task_total : 0}%`,
                }}
              />
              <span className="kb-note__progress-label">{prog}</span>
            </span>
          )}
        </div>
        {isMobile ? (
          <div className="kb-note__actions kb-note__actions--phone">
            {editing ? (
              <>
                <button
                  type="button"
                  className="kb-note__btn kb-triage-wordbtn"
                  data-testid="note-save"
                  onClick={onSave}
                  disabled={busy}
                >
                  <Icon.Check aria-hidden="true" /> Save
                </button>
                <IconBtn
                  label="Cancel"
                  icon={<Icon.X aria-hidden="true" />}
                  testId="note-cancel"
                  className="kb-triage-ibtn"
                  disabled={busy}
                  onClick={cancelEdit}
                />
              </>
            ) : (
              <>
                <IconBtn
                  label="Edit"
                  icon={<Icon.Pen aria-hidden="true" />}
                  testId="note-edit"
                  className="kb-triage-ibtn"
                  onClick={startEdit}
                />
                <IconBtn
                  label="more actions"
                  icon={<Icon.More aria-hidden="true" />}
                  testId="note-more"
                  className="kb-triage-ibtn"
                  aria-haspopup="dialog"
                  aria-expanded={moreOpen}
                  disabled={busy}
                  onClick={() => setMoreOpen(true)}
                />
                <MoreSheet
                  open={moreOpen}
                  onClose={() => setMoreOpen(false)}
                  title="note actions"
                  rows={[
                    {
                      icon: <Icon.Trash />,
                      label: "Delete note",
                      danger: true,
                      testId: "note-delete",
                      onSelect: () => {
                        setTimeout(() => void onDelete(), 0);
                      },
                    },
                  ]}
                />
              </>
            )}
          </div>
        ) : (
          <div className="kb-note__actions">
            {editing ? (
              <>
                <button type="button" className="kb-note__btn" onClick={onSave} disabled={busy}>
                  Save
                </button>
                <button type="button" className="kb-note__btn" onClick={cancelEdit} disabled={busy}>
                  Cancel
                </button>
              </>
            ) : (
              <>
                <button type="button" className="kb-note__btn" onClick={startEdit}>
                  Edit
                </button>
                <button
                  type="button"
                  className="kb-note__btn kb-note__btn--danger"
                  onClick={onDelete}
                  disabled={busy}
                >
                  Delete
                </button>
              </>
            )}
          </div>
        )}
      </header>

      {actionErr && (
        <div className="kb-note__err" role="alert">
          {actionErr}
        </div>
      )}
      {editing && restored && (
        <p className="kb-note__restored" role="status">
          This text was never saved: Save keeps it, Cancel discards it.
          {restored === "changed" && " The note has changed since you typed it, and saving replaces it."}
        </p>
      )}

      {editing ? (
        <MarkdownEditor
          value={draftBody}
          onChange={(v) => onType(draftTitle, v)}
          autoFocus={!startEditing || !!restored}
          ariaLabel="note body"
          placeholder={
            "Write the note in Markdown.\nTodo items: - [ ] do a thing\nLink anything: [[title]]"
          }
          textareaClassName="kb-note__editor-input"
          wikilinkKb={kb}
          onSubmit={() => void onSave()}
          renderPreview={(v) => <NoteMarkdown body={v} links={note.links} />}
        />
      ) : (
        <>
          <NoteMarkdown
            body={note.body_md}
            onToggle={onToggle}
            links={note.links}
            codeDoors={codeDoors}
          />
          <form
            className="kb-note__add"
            onSubmit={(e) => {
              e.preventDefault();
              onAddTask();
            }}
          >
            <input
              className="kb-note__add-input"
              value={newTask}
              onChange={(e) => setNewTask(e.target.value)}
              placeholder="add a task…"
              aria-label="add a task"
            />
            <button type="submit" className="kb-note__btn" disabled={busy || !newTask.trim()}>
              Add
            </button>
          </form>
          <BacklinksSection kb={kb} id={id} />
        </>
      )}
    </div>
  );
}
