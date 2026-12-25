import { useEffect, useId, useRef, useState } from "react";
import type { CSSProperties, TouchEvent as RTouchEvent } from "react";
import { Link } from "react-router-dom";
import type { InboxItem } from "../api/inbox";
import { artifactHref } from "../lib/artifactHref";
import { readDraft } from "../lib/drafts";
import { anchorWords, authorWord, plainExcerpt } from "../lib/inboxText";
import { relativeAge } from "../lib/time";
import InboxAnswer from "./InboxAnswer";
import { useConfirm } from "./ConfirmProvider";
import { toast } from "../lib/toast";
import { Icon } from "@kb/ui/icons";
import { AttentionMark } from "@kb/ui/AttentionMark";
import {
  clampSwipeDelta,
  resolveSwipeAction,
  swipeHintStrength,
} from "./inboxSwipe";

// W1.mobile — inbox triage: per-item actions on every comment row (resolve /
// reply / open), a per-artifact archive (the existing exclusion, one per card
// header, not per comment), and two mobile-only affordances layered on top
// of the SAME three actions: a thumb-zone action rail (large touch targets,
// appears while a row is "active") and swipe-to-reveal on the row itself.
//
// The per-row buttons below are the e2e contract (`data-kb-act="inbox-
// resolve"`/`"inbox-reply"`/`"inbox-archive"`) on desktop. PH2-TRIAGE-B: on a
// phone (`swipeEnabled`) they are NOT rendered (TSX, not CSS): the thumb rail
// plus swipe are the one visible action path, so a row never offers three.
// Swipe and the rail call the exact same handlers as the buttons.
// The rail's own buttons carry `-rail` suffixed data-kb-act names so a
// selector never has to disambiguate two live matches for the same target.
//
// Reply answers in place (InboxAnswer.tsx) on both; the reader is one link away.

/// A comment the agent wrote that nobody has answered yet: the one row kind
/// that is waiting on the operator. Pure, so the phone mark is testable.
export function awaitingReply(item: Pick<InboxItem, "author" | "reply_count">): boolean {
  return item.author === "claude" && item.reply_count === 0;
}

export const SWIPE_HINT_KEY = "kb:inbox:swipe-hint";
export const SWIPE_HINT_TEXT = "Swipe a row right to resolve, left to reply.";
let swipeHintShownThisLoad = false;

/// Show the swipe hint toast at most once per browser (one localStorage key);
/// when storage throws (private mode) at most once per page load. Returns
/// whether it showed. Phone-only: the caller gates on `useIsMobile()`.
export function showSwipeHintOnce(): boolean {
  if (swipeHintShownThisLoad) return false;
  try {
    if (globalThis.localStorage?.getItem(SWIPE_HINT_KEY)) {
      swipeHintShownThisLoad = true;
      return false;
    }
  } catch {
    /* storage unavailable: fall back to once per load */
  }
  swipeHintShownThisLoad = true;
  try {
    globalThis.localStorage?.setItem(SWIPE_HINT_KEY, "1");
  } catch {
    /* ignored */
  }
  toast.info(SWIPE_HINT_TEXT);
  return true;
}

/// Test seam: forget the per-load flag.
export function resetSwipeHintForTest(): void {
  swipeHintShownThisLoad = false;
}

export type InboxTarget = {
  kb: string;
  artifactId: string;
  commentId: string;
  sourceRelative: string | null;
  title: string;
};

/// Resolve one comment and offer the way back: a swipe or a slip of the pointer
/// must not take a thread away for good.
export function resolveWithUndo(
  kb: string,
  artifactId: string,
  commentId: string,
  onResolve: (kb: string, artifactId: string, commentId: string) => Promise<void>,
  onReopen: (kb: string, artifactId: string, commentId: string) => Promise<void>,
): void {
  void onResolve(kb, artifactId, commentId).then(
    () => {
      toast.ok("Comment resolved", {
        label: "Undo",
        onClick: () => {
          onReopen(kb, artifactId, commentId).catch(() =>
            toast.err("Couldn't reopen comment"),
          );
        },
      });
    },
    () => {
      toast.err("Couldn't resolve comment");
    },
  );
}

/// The focused Resolve button goes away with its row: hand the keyboard to the
/// next row's button (the one before, at the end of the list).
function focusNeighbour(from: HTMLElement): void {
  const all = Array.from(
    document.querySelectorAll<HTMLElement>('[data-kb-act="inbox-resolve"]'),
  );
  const at = all.indexOf(from);
  if (at < 0) return;
  (all[at + 1] ?? all[at - 1])?.focus();
}

/// Build the reply deep-link: the reader with the comments panel pre-opened
/// AND the specific comment named. `artifactHref`'s `panel` option is owned
/// by `lib/artifactHref.ts` (out of this phase's file ownership); the
/// `comment` query param is this phase's own addition to the same URL, so
/// it's appended here rather than growing `ArtifactHrefOpts`.
export function inboxReplyHref(
  kb: string,
  sourceRelative: string,
  commentId: string,
): string {
  const base = artifactHref(kb, sourceRelative, { panel: "comments" });
  const sep = base.includes("?") ? "&" : "?";
  return `${base}${sep}comment=${encodeURIComponent(commentId)}`;
}

function archiveConfirmCopy(title: string) {
  return {
    title: "Archive from the index?",
    body: `Archive “${title}” out of search and the gallery? Comments and reading history survive — re-include it any time from Settings → Excluded.`,
    confirmLabel: "Archive",
  };
}

/// Per-artifact "archive artifact" button — lives in the card header, NOT
/// per comment (a card may have several open comments; archiving is a
/// per-file decision). Reuses `excludeArtifact` via the `onArchive` prop
/// (threaded from `useInbox().archiveArtifact`), confirm-guarded (#32).
export function ArchiveArtifactButton({
  kb,
  artifactId,
  sourceRelative,
  title,
  onArchive,
}: {
  kb: string;
  artifactId: string;
  sourceRelative: string | null;
  title: string;
  onArchive: (
    kb: string,
    artifactId: string,
    sourceRelative: string,
  ) => Promise<void>;
}) {
  const confirm = useConfirm();
  if (!sourceRelative) return null; // no path to exclude — dead artifact row
  return (
    <button
      type="button"
      className="inbox-card__archive"
      data-kb-act="inbox-archive"
      aria-label="archive artifact"
      title="archive artifact — comments + reading history survive; re-include from Settings → Excluded"
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        void (async () => {
          const ok = await confirm(archiveConfirmCopy(title));
          if (!ok) return;
          try {
            await onArchive(kb, artifactId, sourceRelative);
            toast.ok("archived — reversible in Settings → Excluded");
          } catch (err) {
            toast.err(
              `archive failed: ${err instanceof Error ? err.message : String(err)}`,
            );
          }
        })();
      }}
    >
      <Icon.EyeOff aria-hidden="true" /> Archive
    </button>
  );
}

export function InboxCommentRow({
  kb,
  artifactId,
  sourceRelative,
  item,
  active,
  isNew = false,
  showAge = false,
  answering,
  swipeEnabled,
  onActivate,
  onAnswering,
  onAnswer,
  onResolve,
  onReopen,
}: {
  kb: string;
  artifactId: string;
  sourceRelative: string | null;
  item: InboxItem;
  active: boolean;
  /// There was activity on it since this browser last showed the inbox.
  isNew?: boolean;
  /// The card head carries the time of its newest comment; with several
  /// comments in one card each says its own.
  showAge?: boolean;
  /// The answer field is open under this row.
  answering: boolean;
  /// Gates BOTH tap-to-activate and the swipe gesture — mobile-only
  /// (`useIsMobile()` at the route), so desktop keeps today's exact DOM
  /// (buttons render there too, just never gain the touch/click wiring).
  swipeEnabled: boolean;
  onActivate: (commentId: string | null) => void;
  /// Open the answer field of a row (null closes it). One at a time.
  onAnswering: (commentId: string | null) => void;
  onAnswer: (
    kb: string,
    artifactId: string,
    commentId: string,
    body: string,
  ) => Promise<void>;
  onResolve: (kb: string, artifactId: string, commentId: string) => Promise<void>;
  onReopen: (kb: string, artifactId: string, commentId: string) => Promise<void>;
}) {
  const [dragX, setDragX] = useState(0);
  const [dragging, setDragging] = useState(false);
  const touchRef = useRef<{ x: number; y: number; locked: boolean } | null>(null);
  const replyRef = useRef<HTMLButtonElement>(null);
  const answerId = useId();
  // A row whose thread is open is being read and written in: no swipe, no tap.
  const gestures = swipeEnabled && !answering;

  // Text begun and not sent. Read again when the field closes, which is when it
  // was written; the field's own cleanup runs before this effect.
  const [unsent, setUnsent] = useState(false);
  useEffect(() => {
    setUnsent(
      !answering && readDraft(kb, artifactId, `reply:${item.comment_id}`).trim() !== "",
    );
  }, [answering, kb, artifactId, item.comment_id]);

  function doResolve() {
    resolveWithUndo(kb, artifactId, item.comment_id, onResolve, onReopen);
  }

  function doReply() {
    if (!sourceRelative) return;
    onActivate(null);
    onAnswering(item.comment_id);
  }

  function closeAnswer() {
    onAnswering(null);
    replyRef.current?.focus();
  }

  function resetDrag() {
    touchRef.current = null;
    setDragging(false);
    setDragX(0);
  }

  function onTouchStart(e: RTouchEvent<HTMLLIElement>) {
    const t = e.touches[0];
    touchRef.current = { x: t.clientX, y: t.clientY, locked: false };
    setDragging(true);
  }

  function onTouchMove(e: RTouchEvent<HTMLLIElement>) {
    const start = touchRef.current;
    if (!start) return;
    const t = e.touches[0];
    const dx = t.clientX - start.x;
    const dy = t.clientY - start.y;
    if (!start.locked) {
      // Don't commit to an axis until the drag is unambiguous — a mostly
      // vertical drag is a page scroll, never hijacked into a swipe.
      if (Math.abs(dx) < 10 && Math.abs(dy) < 10) return;
      if (Math.abs(dy) > Math.abs(dx)) {
        resetDrag();
        return;
      }
      start.locked = true;
    }
    setDragX(clampSwipeDelta(dx));
  }

  function onTouchEnd() {
    const action = resolveSwipeAction(dragX);
    resetDrag();
    if (action === "resolve") doResolve();
    else if (action === "reply") doReply();
  }

  const resolveStrength = dragX > 0 ? swipeHintStrength(dragX) : 0;
  const replyStrength = dragX < 0 ? swipeHintStrength(dragX) : 0;
  const openHref = sourceRelative
    ? inboxReplyHref(kb, sourceRelative, item.comment_id)
    : null;
  const bodyStyle: CSSProperties | undefined = gestures
    ? {
        transform: dragX ? `translateX(${dragX}px)` : undefined,
        transition: dragging ? "none" : undefined,
      }
    : undefined;

  return (
    <li
      className={`inbox-comment${active ? " inbox-comment--active" : ""}`}
      onClick={gestures ? () => onActivate(active ? null : item.comment_id) : undefined}
      onTouchStart={gestures ? onTouchStart : undefined}
      onTouchMove={gestures ? onTouchMove : undefined}
      onTouchEnd={gestures ? onTouchEnd : undefined}
      onTouchCancel={gestures ? resetDrag : undefined}
    >
      {gestures && (
        <>
          <span
            className="inbox-comment__hint inbox-comment__hint--resolve"
            aria-hidden="true"
            style={{ opacity: resolveStrength }}
          >
            <Icon.Check /> resolve
          </span>
          <span
            className="inbox-comment__hint inbox-comment__hint--reply"
            aria-hidden="true"
            style={{ opacity: replyStrength }}
          >
            reply <Icon.Reply />
          </span>
        </>
      )}
      <div className="inbox-comment__body" style={bodyStyle}>
        <div className="inbox-comment__main">
          <p className="inbox-comment__by">
            <span className={`inbox-comment__author inbox-comment__author--${item.author}`}>
              {authorWord(item)}
            </span>
            {awaitingReply(item) && (
              <span className="inbox-comment__needs">
                <AttentionMark kind="asks" />
                <span aria-hidden="true">needs you</span>
              </span>
            )}
            {isNew && (
              <span
                className="inbox-comment__new"
                title="Something happened here since you last opened the inbox"
              >
                new
              </span>
            )}
            {unsent && (
              <span className="inbox-comment__unsent">
                <Icon.Pen aria-hidden="true" /> answer not sent
              </span>
            )}
            <span className="inbox-comment__anchor">{anchorWords(item.anchor)}</span>
            {item.stale && (
              <span
                className="inbox-comment__stale"
                title="The document changed and the place of this comment was not found again"
              >
                <Icon.Warn aria-hidden="true" /> place changed
              </span>
            )}
            {item.reply_count > 0 && (
              <span className="inbox-comment__replies">
                {item.reply_count} repl{item.reply_count === 1 ? "y" : "ies"}
              </span>
            )}
            {showAge && (
              <span
                className="inbox-comment__age"
                title={new Date(item.updated_at * 1000).toLocaleString()}
              >
                {relativeAge(item.updated_at)}
              </span>
            )}
          </p>
          {!answering && (
            <p className="inbox-comment__excerpt">{plainExcerpt(item.excerpt)}</p>
          )}
        </div>
        {!swipeEnabled && (
          <span className="inbox-comment__actions">
            <button
              type="button"
              className="inbox-comment__act inbox-comment__act--resolve"
              data-kb-act="inbox-resolve"
              aria-label="resolve comment"
              title="resolve"
              onClick={(e) => {
                e.stopPropagation();
                focusNeighbour(e.currentTarget);
                doResolve();
              }}
            >
              <Icon.Check aria-hidden="true" /> Resolve
            </button>
            <button
              ref={replyRef}
              type="button"
              className="inbox-comment__act inbox-comment__act--reply"
              data-kb-act="inbox-reply"
              aria-label="reply to comment"
              aria-expanded={answering}
              aria-controls={answering ? answerId : undefined}
              title={sourceRelative ? "reply here" : "artifact no longer indexed"}
              disabled={!sourceRelative}
              onClick={(e) => {
                e.stopPropagation();
                if (answering) closeAnswer();
                else doReply();
              }}
            >
              <Icon.Reply aria-hidden="true" /> Reply
            </button>
            {openHref && (
              <Link
                className="inbox-comment__act"
                data-kb-act="inbox-open"
                to={openHref}
                title="open the document at this comment"
              >
                <Icon.OpenInReader aria-hidden="true" /> Open
              </Link>
            )}
          </span>
        )}
      </div>
      {answering && (
        <InboxAnswer
          id={answerId}
          kb={kb}
          artifactId={artifactId}
          item={item}
          href={openHref}
          onAnswer={(body) => onAnswer(kb, artifactId, item.comment_id, body)}
          onResolve={doResolve}
          onClose={closeAnswer}
        />
      )}
    </li>
  );
}

/// Mobile thumb-zone rail — a fixed bottom bar with large (≥44px) copies of
/// the same three actions, shown while `target` is set (a row tapped
/// active). Mounted only via `useIsMobile()` at the route, so desktop DOM
/// never gains this element.
export function InboxActionRail({
  target,
  onResolve,
  onReopen,
  onReply,
  onArchive,
  onDismiss,
}: {
  target: InboxTarget | null;
  onResolve: (kb: string, artifactId: string, commentId: string) => Promise<void>;
  onReopen: (kb: string, artifactId: string, commentId: string) => Promise<void>;
  /// Open the answer field under the row.
  onReply: (commentId: string) => void;
  onArchive: (
    kb: string,
    artifactId: string,
    sourceRelative: string,
  ) => Promise<void>;
  onDismiss: () => void;
}) {
  const confirm = useConfirm();
  if (!target) return null;
  const { kb, artifactId, commentId, sourceRelative, title } = target;

  return (
    <div className="inbox-rail" data-testid="inbox-thumb-rail" role="toolbar" aria-label="comment actions">
      <button
        type="button"
        className="inbox-rail__btn inbox-rail__btn--resolve"
        data-kb-act="inbox-resolve-rail"
        aria-label="resolve comment"
        onClick={() => {
          onDismiss();
          resolveWithUndo(kb, artifactId, commentId, onResolve, onReopen);
        }}
      >
        <Icon.Check />
        <span>resolve</span>
      </button>
      <button
        type="button"
        className="inbox-rail__btn inbox-rail__btn--reply"
        data-kb-act="inbox-reply-rail"
        aria-label="reply to comment"
        disabled={!sourceRelative}
        onClick={() => {
          if (!sourceRelative) return;
          onDismiss();
          onReply(commentId);
        }}
      >
        <Icon.Reply />
        <span>reply</span>
      </button>
      <button
        type="button"
        className="inbox-rail__btn inbox-rail__btn--archive"
        data-kb-act="inbox-archive-rail"
        aria-label="archive artifact"
        disabled={!sourceRelative}
        onClick={() => {
          if (!sourceRelative) return;
          void (async () => {
            const ok = await confirm(archiveConfirmCopy(title));
            if (!ok) return;
            onDismiss();
            try {
              await onArchive(kb, artifactId, sourceRelative);
              toast.ok("archived — reversible in Settings → Excluded");
            } catch (err) {
              toast.err(
                `archive failed: ${err instanceof Error ? err.message : String(err)}`,
              );
            }
          })();
        }}
      >
        <Icon.EyeOff />
        <span>archive</span>
      </button>
    </div>
  );
}
