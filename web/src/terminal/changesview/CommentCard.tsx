// A comment where it stands in a diff: its text, or the field it is written in. Leaving the field keeps what was
// typed, marked as not saved; only Delete takes text away, and that can be undone. Text is a text node.

import { memo, useEffect, useId, useRef, type KeyboardEvent, type ReactElement } from "react";
import { placeWords } from "./anchor";
import { leaveComment, saveComment, typeComment, type ReviewComment } from "./reviewStore";

export interface CommentCardProps {
  termId: string;
  c: ReviewComment;
  editing: boolean;
  onEdit: (id: string | null) => void;
  onDelete: (c: ReviewComment) => void;
  /** Its lines are not here: the card shows its copy of them, and this says why. */
  lost?: string;
}

export const CommentCard = memo(function CommentCard({ termId, c, editing, onEdit, onDelete, lost }: CommentCardProps): ReactElement {
  const field = useRef<HTMLTextAreaElement>(null);
  const editBtn = useRef<HTMLButtonElement>(null);
  const hintId = useId();
  const where = placeWords(c.at);
  const unsaved = c.draft !== undefined;
  // The field takes the keyboard when it opens; the card has it back when the field closes.
  const was = useRef(false);
  useEffect(() => {
    if (editing) field.current?.focus();
    else if (was.current && document.activeElement === document.body) editBtn.current?.focus({ preventScroll: true });
    was.current = editing;
  }, [editing]);

  const save = (): void => {
    saveComment(termId, c.id);
    onEdit(null);
  };
  const leave = (): void => {
    leaveComment(termId, c.id);
    onEdit(null);
  };
  const onKey = (e: KeyboardEvent): void => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape") {
      // The field is the top layer: Escape ends here.
      e.preventDefault();
      e.stopPropagation();
      leave();
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      save();
    }
  };

  return (
    <div className="kb-chgv__comment" data-testid="review-comment" data-id={c.id} data-lost={lost === undefined ? undefined : ""}>
      <p className="kb-chgv__where">
        {where}
        {lost === undefined ? null : (
          <span className="kb-chgv__lost" data-testid="review-comment-lost">
            {" "}
            {lost}
          </span>
        )}
      </p>
      {lost !== undefined && c.at !== null ? <pre className="kb-chgv__quote">{c.at.quote.join("\n")}</pre> : null}
      {editing ? (
        <>
          <textarea
            ref={field}
            className="kb-chgv__field"
            data-testid="review-comment-field"
            aria-label={`Comment. ${where} of ${c.path}`}
            aria-describedby={hintId}
            placeholder="What should be different?"
            rows={3}
            value={c.draft ?? c.text}
            onChange={(e) => typeComment(termId, c.id, e.target.value)}
            onKeyDown={onKey}
          />
          <div className="kb-chgv__acts">
            <button type="button" className="kb-chgv__btn kb-chgv__btn--main" data-testid="review-comment-save" onClick={save}>
              Save
            </button>
            <button type="button" className="kb-chgv__btn" data-testid="review-comment-leave" onClick={leave}>
              Close
            </button>
            {c.text !== "" || (c.draft ?? "").trim() !== "" ? (
              <button type="button" className="kb-chgv__btn" data-testid="review-comment-delete" onClick={() => onDelete(c)}>
                Delete
              </button>
            ) : null}
            <span className="kb-chgv__hint" id={hintId}>
              Ctrl and Enter save. Escape closes and keeps the text.
            </span>
          </div>
        </>
      ) : (
        <>
          <p className="kb-chgv__text" dir="auto" data-testid="review-comment-text">
            {c.draft ?? c.text}
          </p>
          <div className="kb-chgv__acts">
            {unsaved ? (
              <>
                <span className="kb-chgv__lost" data-testid="review-comment-unsaved">
                  Not saved yet
                </span>
                <button type="button" className="kb-chgv__btn" data-testid="review-comment-save" onClick={save}>
                  Save
                </button>
              </>
            ) : null}
            <button
              ref={editBtn}
              type="button"
              className="kb-chgv__btn"
              data-testid="review-comment-edit"
              aria-label={`Edit the comment on ${where.toLowerCase()}`}
              onClick={() => onEdit(c.id)}
            >
              {unsaved ? "Go on" : "Edit"}
            </button>
            <button
              type="button"
              className="kb-chgv__btn"
              data-testid="review-comment-delete"
              aria-label={`Delete the comment on ${where.toLowerCase()}`}
              onClick={() => onDelete(c)}
            >
              Delete
            </button>
          </div>
        </>
      )}
    </div>
  );
});
