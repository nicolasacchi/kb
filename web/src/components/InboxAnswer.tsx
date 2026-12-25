import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { InboxItem } from "../api/inbox";
import { useReview } from "../hooks/useReview";
import { relTime } from "../lib/commentFmt";
import { useDraft } from "../lib/drafts";
import { authorWord } from "../lib/inboxText";
import { toast } from "../lib/toast";
import CommentBody from "./CommentBody";
import { CANNED, QuickButtons, threadAwaitsResponse } from "./QuickButtons";

// The thread of one inbox comment, opened under its row: the whole text as
// Markdown, the answers so far, and a field to answer without leaving the page.
//
// The text lives in the draft slot the reader uses for the same comment
// (`reply:<commentId>`, lib/drafts.ts), so an answer begun here goes on there
// and the other way round, and a reload loses nothing.

export default function InboxAnswer({
  id,
  kb,
  artifactId,
  item,
  href,
  onAnswer,
  onResolve,
  onClose,
}: {
  /// The element id the row's button points at (`aria-controls`).
  id: string;
  kb: string;
  artifactId: string;
  item: InboxItem;
  /// The reader, opened at this comment. Null when the document is gone.
  href: string | null;
  /// Rejects when the daemon did not take the answer.
  onAnswer: (body: string) => Promise<void>;
  onResolve: () => void;
  onClose: () => void;
}) {
  const review = useReview(kb, artifactId);
  const comment = review.file?.comments.find((c) => c.id === item.comment_id) ?? null;
  const draft = useDraft(kb, artifactId, `reply:${item.comment_id}`);
  const [busy, setBusy] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);

  // Opening it puts the keyboard where the work is.
  useEffect(() => {
    field.current?.focus();
  }, []);

  const send = async (body: string, resolve: boolean, fromField: boolean) => {
    const text = body.trim();
    if (!text || busy) return;
    setBusy(true);
    try {
      await onAnswer(text);
    } catch {
      setBusy(false);
      toast.err("The answer was not sent. Your text is still here.");
      return;
    }
    if (fromField) draft.clear();
    if (resolve) onResolve();
    else toast.ok("Answer sent");
    onClose();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.nativeEvent.isComposing) return;
    if (e.key === "Escape") {
      e.stopPropagation();
      onClose();
    } else if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      void send(draft.text, false, true);
    }
  };

  const replies = comment?.replies ?? [];
  const last = replies.length > 0 ? replies[replies.length - 1] : comment;
  const choices = last?.choices ?? [];
  const quick =
    choices.length > 0 ? choices : comment && threadAwaitsResponse(comment) ? CANNED : [];
  const canSend = !busy && draft.text.trim().length > 0;

  return (
    <div className="inbox-answer" id={id} onKeyDown={onKeyDown} data-testid="inbox-answer">
      <CommentBody
        className="inbox-answer__body"
        body={comment?.body ?? item.excerpt}
        kb={kb}
        id={artifactId}
      />
      {replies.map((r) => (
        <div key={r.id} className="inbox-answer__reply">
          <p className="inbox-answer__by">
            <span className={`inbox-comment__author inbox-comment__author--${r.author}`}>
              {authorWord(r)}
            </span>
            <span>{relTime(r.createdAt)}</span>
          </p>
          <CommentBody className="inbox-answer__body" body={r.body} kb={kb} id={artifactId} />
        </div>
      ))}
      {!comment && review.error !== null && (
        <p className="inbox-answer__note" role="alert">
          The whole thread could not be read. You can still answer.
        </p>
      )}
      {!comment && review.error === null && review.loading && (
        <p className="inbox-answer__note" role="status">
          Loading the thread…
        </p>
      )}
      <QuickButtons items={quick} onChoose={(body, resolve) => void send(body, resolve, false)} />
      <textarea
        ref={field}
        className="inbox-answer__field"
        data-testid="inbox-answer-text"
        aria-label="your answer"
        placeholder="Your answer. Markdown works."
        rows={3}
        value={draft.text}
        onChange={(e) => draft.setText(e.target.value)}
      />
      <div className="inbox-answer__acts">
        <button
          type="button"
          className="inbox-answer__btn inbox-answer__btn--send"
          data-kb-act="inbox-answer-send"
          title="Ctrl+Enter"
          disabled={!canSend}
          onClick={() => void send(draft.text, false, true)}
        >
          <Icon.Send aria-hidden="true" /> {busy ? "Sending" : "Send"}
        </button>
        <button
          type="button"
          className="inbox-answer__btn"
          data-kb-act="inbox-answer-resolve"
          disabled={!canSend}
          onClick={() => void send(draft.text, true, true)}
        >
          <Icon.Check aria-hidden="true" /> Send and resolve
        </button>
        <button
          type="button"
          className="inbox-answer__btn"
          data-kb-act="inbox-answer-close"
          onClick={onClose}
        >
          Close
        </button>
        {draft.text.trim() !== "" && (
          <span className="inbox-answer__note">Kept in this browser until you send it.</span>
        )}
        {href && (
          <Link className="inbox-answer__open" to={href}>
            Open in the document
          </Link>
        )}
      </div>
    </div>
  );
}
