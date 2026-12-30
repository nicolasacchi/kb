import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import type { ListEntry } from "../../api/client";
import { entryTrailHref, nextReadToggle } from "../../lib/listTrail";
import { useIsMobile } from "../../hooks/useIsMobile";

// RL-track — one ordered entry on the list detail page.
//
//   #idx ○|◐|● [title → trail href]                 [↑] [↓] [×]
//        §section folder ~Nm ⚠stale  add a note…
//        note (click-to-edit)
//
// The title has a line of its own, so a long one is never cut in the middle
// of a word by the folder beside it.
//
// The read-dot shows the EFFECTIVE state (override ring when manual).
// Reorder surfaces three ways: the ↑/↓ buttons (primary, keyboard-
// accessible), Alt+↑/↓ on the focused row, and HTML5 drag-and-drop on
// the row (enhancement — no dnd library; lists are human-scale).

export const READ_DOT: Record<string, string> = {
  unread: "○",
  in_progress: "◐",
  read: "●",
};

// The read mark: a ring (unread), a half disc (in progress) or a disc with a check (read). A shape, never colour
// alone; the unicode glyphs above stay for the queue bar.
function ReadMark({ state, size }: { state: string; size: number }) {
  const common = { viewBox: "0 0 16 16", width: size, height: size, "aria-hidden": true as const, focusable: false as const };
  if (state === "read")
    return (
      <svg {...common}>
        <circle cx="8" cy="8" r="7" fill="currentColor" />
        <path d="M4.8 8.2l2.2 2.2 4.2-4.4" fill="none" stroke="var(--bg)" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    );
  if (state === "in_progress")
    return (
      <svg {...common}>
        <circle cx="8" cy="8" r="6.4" fill="none" stroke="currentColor" strokeWidth="1.6" />
        <path d="M8 1.6a6.4 6.4 0 0 1 0 12.8z" fill="currentColor" />
      </svg>
    );
  return (
    <svg {...common}>
      <circle cx="8" cy="8" r="6.4" fill="none" stroke="currentColor" strokeWidth="1.6" />
    </svg>
  );
}

function anchorChip(e: ListEntry): { label: string; title: string } | null {
  const a = e.anchor;
  if (!a) return null;
  if (a.kind === "section")
    return { label: `§${a.id}`, title: a.snippet ?? `section ${a.id}` };
  if (a.kind === "chapter") {
    const leaf = a.path.split(" > ").pop() ?? a.path;
    return { label: `§${leaf}`, title: a.path };
  }
  // W2.16 — a short excerpt reads better at a glance than the generic
  // "❝quote" this used to show for every selection entry; `.kb-listd__chip`
  // is `flex: none` (no CSS ellipsis truncation), so keep this short rather
  // than relying on layout to clip it.
  if (a.kind === "selection") {
    const excerpt = a.snippet.length > 24 ? `${a.snippet.slice(0, 24)}…` : a.snippet;
    return { label: `❝${excerpt}`, title: a.snippet };
  }
  return null;
}

export default function EntryRow({
  entry,
  kb,
  listId,
  onToggleRead,
  onNote,
  onMoveBy,
  onDropBefore,
  onRemove,
  onDragState,
  isStop = true,
  isNext = false,
}: {
  entry: ListEntry;
  kb: string;
  listId: string;
  onToggleRead: (e: ListEntry) => void;
  /** A rejection brings the text back into the editor. */
  onNote: (eid: string, note: string | null) => void | Promise<void>;
  onMoveBy: (eid: string, delta: -1 | 1) => void;
  onDropBefore: (draggedId: string, targetId: string) => void;
  onRemove: (eid: string) => void;
  onDragState: (dragging: string | null) => void;
  /** The one row of the list whose controls are in the Tab order; arrows move between the rows. */
  isStop?: boolean;
  /** The entry "Continue reading" opens. */
  isNext?: boolean;
}) {
  const isMobile = useIsMobile();
  const tab = isStop ? 0 : -1;
  const titleRef = useRef<HTMLAnchorElement | null>(null);
  const [sheetOpen, setSheetOpen] = useState(false);
  const [editingNote, setEditingNote] = useState(false);
  const [noteDraft, setNoteDraft] = useState(entry.note ?? "");
  const noteRef = useRef<HTMLTextAreaElement | null>(null);
  useEffect(() => {
    if (editingNote) noteRef.current?.focus();
  }, [editingNote]);

  const chip = anchorChip(entry);
  const href = entryTrailHref(kb, listId, entry);
  const dotTitle = entry.read_override
    ? `manually marked ${entry.read_override} — click to change`
    : `${entry.read_state.replace("_", " ")} (derived from your reading) — click to override`;

  const saveNote = () => {
    setEditingNote(false);
    const next = noteDraft.trim();
    if (next === (entry.note ?? "")) return;
    void Promise.resolve(onNote(entry.id, next === "" ? null : next)).catch(() => setEditingNote(true));
  };

  const toggle = nextReadToggle(entry);
  const sheetRows: MoreRow[] = [
    ...(!entry.is_session && toggle
      ? [
          {
            icon: <Icon.Eye />,
            label: toggle === "read" ? "Mark as read" : "Mark as unread",
            testId: "entry-act-read",
            onSelect: () => onToggleRead(entry),
          } satisfies MoreRow,
        ]
      : []),
    {
      icon: <Icon.ArrowUp />,
      label: "Move up",
      testId: "entry-act-up",
      onSelect: () => onMoveBy(entry.id, -1),
    },
    {
      icon: <Icon.ArrowDown />,
      label: "Move down",
      testId: "entry-act-down",
      onSelect: () => onMoveBy(entry.id, 1),
    },
    {
      icon: <Icon.Pen />,
      label: entry.note ? "Edit note" : "Add a note",
      testId: "entry-act-note",
      onSelect: () => {
        setNoteDraft(entry.note ?? "");
        setEditingNote(true);
      },
    },
    {
      icon: <Icon.Trash />,
      label: "Remove from list",
      danger: true,
      testId: "entry-act-remove",
      onSelect: () => onRemove(entry.id),
    },
  ];

  return (
    <li
      className="kb-listd__row"
      data-testid="list-entry"
      data-entry-id={entry.id}
      tabIndex={tab}
      // HTML5 drag has no touch path: a phone reorders from the entry sheet.
      draggable={isMobile ? undefined : true}
      onDragStart={(ev) => {
        ev.dataTransfer.setData("text/kb-entry-id", entry.id);
        ev.dataTransfer.effectAllowed = "move";
        onDragState(entry.id);
      }}
      onDragEnd={() => onDragState(null)}
      onDragOver={(ev) => {
        if (ev.dataTransfer.types.includes("text/kb-entry-id"))
          ev.preventDefault();
      }}
      onDrop={(ev) => {
        const dragged = ev.dataTransfer.getData("text/kb-entry-id");
        if (dragged && dragged !== entry.id) {
          ev.preventDefault();
          onDropBefore(dragged, entry.id);
        }
        onDragState(null);
      }}
      onKeyDown={(ev) => {
        if (ev.key === "Enter" && ev.target === ev.currentTarget) {
          titleRef.current?.click();
          return;
        }
        if (!ev.altKey || (ev.key !== "ArrowUp" && ev.key !== "ArrowDown"))
          return;
        ev.preventDefault();
        onMoveBy(entry.id, ev.key === "ArrowUp" ? -1 : 1);
      }}
    >
      <span className="kb-listd__idx">{entry.position + 1}</span>
      {/* P8 / invariant #25 — session entries have no "read" progress, so the
          read-state dot is suppressed (a neutral, non-interactive marker). */}
      {entry.is_session ? (
        <span
          className="kb-listd__dot is-session"
          title="session transcript — no read state"
          aria-label="session transcript"
        >
          ◆
        </span>
      ) : (
        <button
          type="button"
          className={`kb-listd__dot is-${entry.read_state} ${entry.read_override ? "is-override" : ""}`}
          onClick={() => (isMobile ? setSheetOpen(true) : onToggleRead(entry))}
          title={isMobile ? "entry actions" : dotTitle}
          aria-label={`read state: ${entry.read_state.replace("_", " ")}`}
          tabIndex={tab}
          {...(isMobile ? { "aria-haspopup": "dialog" as const, "aria-expanded": sheetOpen } : {})}
        >
          <ReadMark state={entry.read_state} size={isMobile ? 20 : 14} />
        </button>
      )}
      <div className="kb-listd__body">
        <div className="kb-listd__line">
          {href && !entry.tombstone ? (
            <Link
              className="kb-listd__title"
              to={href}
              title={entry.title ?? entry.source_relative}
              tabIndex={tab}
              ref={titleRef}
            >
              <span className="kb-listd__title-text">{entry.title ?? entry.source_relative}</span>
            </Link>
          ) : (
            <span className="kb-listd__title is-dead">
              <span className="kb-listd__title-text">{entry.title ?? entry.source_relative ?? entry.artifact_id}</span>
            </span>
          )}
        </div>
        <div className="kb-listd__meta">
          {isNext && <span className="kb-listd__next">Next</span>}
          {entry.tombstone && <span className="kb-listd__gone">no longer in the kb</span>}
          {chip && (
            <span className="kb-listd__chip" title={chip.title}>
              {chip.label}
            </span>
          )}
          {entry.folder ? (
            <span className="kb-listd__folder" title={entry.folder}>
              {entry.folder}
            </span>
          ) : null}
          {entry.est_minutes != null && (
            <span className="kb-listd__min">~{entry.est_minutes}m</span>
          )}
          {entry.anchor_stale && (
            <span
              className="kb-listd__stale"
              title="the section this entry targets no longer resolves in the artifact — re-anchor via `kb list reanchor`"
            >
              ⚠ stale
            </span>
          )}
          {!isMobile && !entry.note && !editingNote && (
            <button
              type="button"
              className="kb-listd__note is-empty"
              tabIndex={tab}
              onClick={() => {
                setNoteDraft("");
                setEditingNote(true);
              }}
            >
              add a note…
            </button>
          )}
        </div>
        {editingNote ? (
          <textarea
            ref={noteRef}
            className="kb-listd__note-edit"
            rows={2}
            value={noteDraft}
            onChange={(ev) => setNoteDraft(ev.target.value)}
            onBlur={saveNote}
            onKeyDown={(ev) => {
              if (ev.key === "Enter" && (ev.metaKey || ev.ctrlKey)) saveNote();
              if (ev.key === "Escape") {
                setNoteDraft(entry.note ?? "");
                setEditingNote(false);
              }
            }}
            aria-label="entry note"
          />
        ) : !entry.note ? null : isMobile ? (
          <span className="kb-listd__note kb-listd__note--static">{entry.note}</span>
        ) : (
          <button
            type="button"
            className="kb-listd__note"
            tabIndex={tab}
            onClick={() => {
              setNoteDraft(entry.note ?? "");
              setEditingNote(true);
            }}
            title="edit note"
          >
            {entry.note}
          </button>
        )}
      </div>
      {isMobile ? (
        <>
          {entry.is_session && (
            <span className="kb-listd__acts kb-listd__acts--phone">
              <IconBtn
                label="entry actions"
                icon={<Icon.More aria-hidden="true" />}
                className="kb-triage-ibtn"
                aria-haspopup="dialog"
                aria-expanded={sheetOpen}
                onClick={() => setSheetOpen(true)}
              />
            </span>
          )}
          <MoreSheet open={sheetOpen} onClose={() => setSheetOpen(false)} title="entry actions" rows={sheetRows} />
        </>
      ) : (
        <span className="kb-listd__acts">
          <button
            type="button"
            className="kb-listd__act"
            onClick={() => onMoveBy(entry.id, -1)}
            tabIndex={tab}
            title="move up (Alt+↑)"
            aria-label="move up"
          >
            ↑
          </button>
          <button
            type="button"
            className="kb-listd__act"
            onClick={() => onMoveBy(entry.id, 1)}
            tabIndex={tab}
            title="move down (Alt+↓)"
            aria-label="move down"
          >
            ↓
          </button>
          <button
            type="button"
            className="kb-listd__act kb-listd__act--rm"
            onClick={() => onRemove(entry.id)}
            tabIndex={tab}
            title="remove from list"
            aria-label="remove entry"
          >
            <Icon.X />
          </button>
        </span>
      )}
    </li>
  );
}
