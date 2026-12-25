import { useState, type FocusEvent, type KeyboardEvent, type ReactNode } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";
import {
  exportListShareBundle,
  listExportUrl,
  lookupArtifact,
  pruneList,
  type ListEntry,
  type ListPatchBody,
  type LookupHit,
} from "../api/client";
import { useListDetail } from "../hooks/useLists";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { continueTarget, entryTrailHref, nextReadToggle } from "../lib/listTrail";
import { ListProgressBar, listStatsLine } from "../components/lists/ListCard";
import EntryRow from "../components/lists/EntryRow";
import { useConfirm } from "../components/ConfirmProvider";
import EbookModal from "../components/EbookModal";
import { saveBlob } from "../lib/download";
import { toast } from "../lib/toast";
import { IconBtn } from "@kb/ui/IconBtn";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";

// RL-track (v0.18) — /lists/:kb/:id: one reading list. Ordered entries
// with derived read state, click-to-edit header + notes, ↑/↓ + drag
// reorder, add-by-path (resolved via /lookup with an inline ambiguity
// picker), md/json export links. All server state rides the
// ["list", kb, id] cache entry; SSE reconciles every mutation.

const later = (fn: () => void) => {
  setTimeout(fn, 0);
};

const failed = (e: unknown) => {
  toast.err(e instanceof Error ? e.message : String(e));
};

// ui/ imports no router: an internal href is a router Link, an export URL is a plain download anchor. Either closes the sheet.
const sheetLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode =>
  href.startsWith("/board/") ? (
    <Link to={href} className={className} onClick={onNavigate}>
      {children}
    </Link>
  ) : (
    <a href={href} download className={className} onClick={onNavigate}>
      {children}
    </a>
  );

function AddEntryRow({
  kb,
  onAdd,
}: {
  kb: string;
  onAdd: (artifactId: string) => Promise<void>;
}) {
  const [value, setValue] = useState("");
  const [busy, setBusy] = useState(false);
  const [candidates, setCandidates] = useState<LookupHit[]>([]);
  const [error, setError] = useState<string | null>(null);

  const add = async (artifactId: string) => {
    try {
      await onAdd(artifactId);
      setValue("");
      setCandidates([]);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  };

  const submit = async () => {
    const q = value.trim();
    if (!q || busy) return;
    setBusy(true);
    setError(null);
    setCandidates([]);
    try {
      // A bare 12-hex token IS an artifact id — skip the lookup.
      if (/^[0-9a-f]{12}$/.test(q)) {
        await add(q);
        return;
      }
      const r = await lookupArtifact(kb, q);
      if (r.kind === "exact" || r.kind === "unique_suffix") {
        await add(r.id);
      } else if (r.kind === "ambiguous") {
        setCandidates(r.candidates);
      } else {
        setError(`no artifact matches ${JSON.stringify(q)} in ${kb}`);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="kb-listd__add">
      <div className="kb-listd__add-row">
        <input
          type="text"
          className="kb-listd__add-input"
          placeholder="Add a document: path, name or id"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") void submit();
          }}
          aria-label="add entry"
        />
        <button
          type="button"
          className="kb-listd__add-btn"
          onClick={() => void submit()}
          disabled={!value.trim() || busy}
        >
          Add
        </button>
      </div>
      {error && (
        <div className="kb-listd__add-err" role="alert">
          {error}
        </div>
      )}
      {candidates.length > 0 && (
        <div className="kb-listd__add-picker" role="group" aria-label="which one do you mean?">
          {candidates.map((c) => (
            <button
              key={c.id}
              type="button"
              className="kb-listd__add-cand"
              onClick={() => void add(c.id)}
            >
              <span className="kb-listd__add-cand-title">
                {c.title ?? c.source_relative}
              </span>
              <span className="kb-listd__add-cand-path">
                {c.source_relative}
              </span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export default function ListDetailRoute() {
  const params = useParams<{ kb: string; id: string }>();
  const { kb, id } = params;
  const navigate = useNavigate();
  const confirm = useConfirm();
  const {
    list,
    entries,
    loading,
    error,
    addEntry,
    updateNote,
    setReadOverride,
    moveBy,
    moveBefore,
    removeEntry,
    patchHeader,
    removeList,
  } = useListDetail(kb, id);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState("");
  const [editingDesc, setEditingDesc] = useState(false);
  const [descDraft, setDescDraft] = useState("");
  const [, setDragging] = useState<string | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [shareBusy, setShareBusy] = useState(false);
  // PH2-TRIAGE-A - phone: the rare verbs live in one More sheet (the footer and the row of text buttons are gone).
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  const [ebookOpen, setEbookOpen] = useState(false);
  useDocumentTitle(list?.title ?? null);

  if (!kb || !id) return <div className="empty">missing list address</div>;
  if (error) {
    return (
      <div className="kb-listd__error" role="alert">
        {error} — <Link to="/lists">back to lists</Link>
      </div>
    );
  }
  if (loading || !list)
    return (
      <div className="kb-listd">
        <LoadingRows rows={6} rowHeight="54px" label="Loading the list" />
      </div>
    );

  const patch = (body: ListPatchBody) => void patchHeader(body).catch(failed);
  const saveTitle = () => {
    setEditingTitle(false);
    const t = titleDraft.trim();
    if (t && t !== list.title) patch({ title: t });
  };
  const saveDesc = () => {
    setEditingDesc(false);
    const d = descDraft.trim();
    if (d !== (list.description ?? "")) patch({ description: d === "" ? null : d });
  };

  // The entries are one tab stop: arrows move between the rows, Tab goes on
  // through the controls of the row that has the focus.
  const stopId = rovingStop(entries.map((e) => e.id), focusId, null);
  const onEntriesFocus = (ev: FocusEvent<HTMLOListElement>) => {
    const eid = (ev.target as HTMLElement).closest<HTMLElement>("[data-entry-id]")?.dataset.entryId;
    if (eid) setFocusId(eid);
  };
  const onEntriesKeyDown = (ev: KeyboardEvent<HTMLOListElement>) => {
    if (ev.altKey || ev.ctrlKey || ev.metaKey || ev.shiftKey) return;
    const at = ev.target as HTMLElement;
    if (!at.matches("[data-entry-id], a.kb-listd__title")) return;
    const rows = Array.from(ev.currentTarget.querySelectorAll<HTMLElement>("[data-entry-id]"));
    const next = rovingIndex(ev.key, rows.findIndex((r) => r.contains(at)), rows.length);
    if (next === null) return;
    ev.preventDefault();
    rows[next]?.focus();
  };

  // Gone at once, and one tap brings it back where it was, note and read mark
  // included. A document that left the kb cannot be added again: no Undo.
  const onRemove = async (eid: string) => {
    const gone = entries.find((e) => e.id === eid);
    if (!gone || !(await removeEntry(eid))) return;
    const name = gone.title ?? gone.source_relative ?? gone.artifact_id;
    const undo = async () => {
      const back = await addEntry({
        artifact_id: gone.artifact_id,
        anchor: gone.anchor ?? null,
        note: gone.note ?? null,
        position: gone.position,
      });
      if (gone.read_override) await setReadOverride(back.id, gone.read_override);
    };
    toast.ok(
      `Removed \u201c${name}\u201d from the list`,
      gone.tombstone ? undefined : { label: "Undo", onClick: () => void undo().catch(failed) },
    );
  };

  const toggleRead = (e: ListEntry) =>
    void setReadOverride(e.id, nextReadToggle(e));

  const cont = continueTarget(entries);
  const contHref = cont && entryTrailHref(kb, id, cont);

  const onDelete = async () => {
    const ok = await confirm({
      title: "Delete this reading list?",
      body: `Delete reading list “${list.title}”? This can't be undone.`,
      confirmLabel: "Delete list",
    });
    if (!ok) return;
    void removeList().then(() => navigate("/lists")).catch(failed);
  };

  // v0.33 Y3 — prune tombstoned entries. SSE `list.updated` refreshes the
  // cache (#23); no manual refetch.
  const tombstoneCount = entries.filter((e) => e.tombstone).length;
  const onPrune = async () => {
    const n = tombstoneCount;
    if (n < 1) return;
    const ok = await confirm({
      title: "Clean up missing entries?",
      body: `Remove ${n} missing entr${n === 1 ? "y" : "ies"} from “${list.title}”? This can't be undone.`,
      confirmLabel: n === 1 ? "Remove 1 missing" : `Remove ${n} missing`,
    });
    if (!ok) return;
    try {
      const r = await pruneList(kb, id);
      toast.ok(
        r.removed === 1
          ? "removed 1 missing entry"
          : `removed ${r.removed} missing entries`,
      );
    } catch (e) {
      toast.err(e instanceof Error ? e.message : String(e));
    }
  };

  const onShare = () => {
    if (!id || shareBusy) return;
    setShareBusy(true);
    exportListShareBundle(kb, id)
      .then((r) => {
        saveBlob(r.filename, r.blob);
        if (r.skipped.length > 0) {
          toast.info(
            `Shared ${r.files} file(s); skipped ${r.skipped.length} tombstoned/unresolvable entr${r.skipped.length === 1 ? "y" : "ies"}`,
          );
        } else if (r.danglers.length > 0) {
          toast.info(
            `Shared ${r.files} file(s); ${r.danglers.length} out-of-list link(s) left as-is`,
          );
        } else {
          toast.ok(`Shared ${r.files} file(s) as ${r.filename}`);
        }
      })
      .catch((e) => {
        toast.err(e instanceof Error ? e.message : String(e));
      })
      .finally(() => setShareBusy(false));
  };

  const moreRows: MoreRow[] = [
    {
      icon: <Icon.Archive />,
      label: list.archived ? "Unarchive" : "Archive",
      testId: "listd-archive",
      pressed: list.archived,
      onSelect: () => patch({ archived: !list.archived }),
    },
    ...(tombstoneCount > 0
      ? [
          {
            icon: <Icon.Unlink />,
            label: tombstoneCount === 1 ? "Clean up 1 missing" : `Clean up ${tombstoneCount} missing`,
            testId: "listd-prune",
            attrs: { "data-kb-act": "list-prune" },
            onSelect: () => later(() => void onPrune()),
          } satisfies MoreRow,
        ]
      : []),
    {
      icon: <Icon.Grid />,
      label: "Open as board",
      testId: "listd-board",
      href: `/board/${kb}/${id}`,
    },
    {
      icon: <Icon.Download />,
      label: "Export markdown",
      testId: "listd-export-md",
      href: listExportUrl(kb, id, "md"),
    },
    {
      icon: <Icon.Download />,
      label: "Export json",
      testId: "listd-export-json",
      href: listExportUrl(kb, id, "json"),
    },
    {
      icon: <Icon.OpenInReader />,
      label: "Make an ebook",
      testId: "listd-ebook",
      attrs: { "data-kb-act": "list-ebook" },
      onSelect: () => later(() => setEbookOpen(true)),
    },
    {
      icon: <Icon.Share />,
      label: shareBusy ? "Sharing\u2026" : "Share (.zip)",
      testId: "listd-share",
      disabled: shareBusy,
      onSelect: onShare,
    },
    {
      icon: <Icon.Trash />,
      label: "Delete list",
      danger: true,
      testId: "listd-delete",
      onSelect: () => later(() => void onDelete()),
    },
  ];

  const titleField = editingTitle ? (
    <input
      type="text"
      className="kb-listd__title-edit"
      value={titleDraft}
      autoFocus
      onChange={(e) => setTitleDraft(e.target.value)}
      onBlur={saveTitle}
      onKeyDown={(e) => {
        if (e.key === "Enter") saveTitle();
        if (e.key === "Escape") setEditingTitle(false);
      }}
      aria-label="list title"
    />
  ) : (
    <h1 className="kb-listd__title-h">
      <button
        type="button"
        className="kb-listd__title-btn"
        title="rename"
        onClick={() => {
          setTitleDraft(list.title);
          setEditingTitle(true);
        }}
      >
        <span className="kb-listd__title">{list.title}</span>
        <Icon.Pen className="kb-listd__pen" aria-hidden="true" />
      </button>
    </h1>
  );

  return (
    <div className="kb-listd" data-testid="list-detail">
      <header className="kb-listd__head">
        {isMobile ? (
          <div className="kb-listd__titlerow kb-listd__titlerow--phone">
            <Link className="kb-listd__back kb-triage-ibtn" to="/lists" aria-label="All lists" title="All lists">
              <Icon.ArrowLeft aria-hidden="true" />
            </Link>
            {titleField}
            <IconBtn
              label={list.pinned ? "unpin" : "pin"}
              icon={<Icon.Pin aria-hidden="true" />}
              testId="listd-pin"
              className={`kb-triage-ibtn ${list.pinned ? "is-on" : ""}`}
              aria-pressed={list.pinned}
              onClick={() => patch({ pinned: !list.pinned })}
            />
            <IconBtn
              label="more actions"
              icon={<Icon.More aria-hidden="true" />}
              testId="listd-more"
              className="kb-triage-ibtn"
              aria-haspopup="dialog"
              aria-expanded={moreOpen}
              onClick={() => setMoreOpen(true)}
            />
            <MoreSheet
              open={moreOpen}
              onClose={() => setMoreOpen(false)}
              title="list actions"
              rows={moreRows}
              renderLink={sheetLink}
            />
          </div>
        ) : (
          <>
          <Link className="kb-listd__back" to="/lists">
            ← All lists
          </Link>
          <div className="kb-listd__titlerow">
            {titleField}
            <span className="kb-list-card__kb">{list.kb}</span>
            <span className="kb-list-card__spacer" />
            <button
              type="button"
              className={`kb-list-card__act ${list.pinned ? "is-on" : ""}`}
              onClick={() => patch({ pinned: !list.pinned })}
              aria-pressed={list.pinned}
            >
              {list.pinned ? "unpin" : "pin"}
            </button>
            <button
              type="button"
              className={`kb-list-card__act ${list.archived ? "is-on" : ""}`}
              onClick={() => patch({ archived: !list.archived })}
              aria-pressed={list.archived}
            >
              {list.archived ? "unarchive" : "archive"}
            </button>
            <button
              type="button"
              className="kb-list-card__act"
              onClick={() => setEbookOpen(true)}
              data-kb-act="list-ebook"
            >
              make an ebook
            </button>
            {tombstoneCount > 0 && (
              <button
                type="button"
                className="kb-list-card__act kb-listd__prune"
                onClick={() => void onPrune()}
                data-kb-act="list-prune"
                title={`remove ${tombstoneCount} tombstoned entr${tombstoneCount === 1 ? "y" : "ies"}`}
              >
                {tombstoneCount === 1
                  ? "Clean up 1 missing"
                  : `Clean up ${tombstoneCount} missing`}
              </button>
            )}
            <button
              type="button"
              className="kb-list-card__act kb-listd__delete"
              onClick={onDelete}
            >
              delete
            </button>
          </div>
          </>
        )}
        {editingDesc ? (
          <input
            type="text"
            className="kb-listd__desc-edit"
            value={descDraft}
            autoFocus
            onChange={(e) => setDescDraft(e.target.value)}
            onBlur={saveDesc}
            onKeyDown={(e) => {
              if (e.key === "Enter") saveDesc();
              if (e.key === "Escape") setEditingDesc(false);
            }}
            aria-label="list description"
          />
        ) : (
          <button
            type="button"
            className={`kb-listd__desc ${list.description ? "" : "is-empty"}`}
            onClick={() => {
              setDescDraft(list.description ?? "");
              setEditingDesc(true);
            }}
            title="edit description"
          >
            {list.description ?? "add a description…"}
            {isMobile && <Icon.Pen className="kb-listd__pen" aria-hidden="true" />}
          </button>
        )}
        <div className="kb-listd__progressrow">
          {entries.length > 0 && <ListProgressBar list={list} />}
          {isMobile && <span className="kb-list-card__kb">{list.kb}</span>}
          <span className="kb-list-card__stats">{listStatsLine(list)}</span>
          {contHref && (
            <Link className="kb-list-card__continue" to={contHref}>
              Continue reading
            </Link>
          )}
          {/* W2.4 — quiet: no board is created here, the GET route's
              empty default makes it implicit on first visit. */}
          {!isMobile && (
            <Link className="kb-listd__board-link" to={`/board/${kb}/${id}`}>
              open as board
            </Link>
          )}
        </div>
      </header>

      <AddEntryRow
        kb={kb}
        onAdd={async (artifactId) => {
          await addEntry({ artifact_id: artifactId });
        }}
      />

      {entries.length === 0 ? (
        <StateCard
          kind="empty"
          icon={<Icon.Tasks />}
          title="No documents yet"
          reason="Add one above, from the menu of an open document, or from the CLI."
          cli={`kb list add "${list.title}" <path>`}
        />
      ) : (
        <ol className="kb-listd__entries" onFocus={onEntriesFocus} onKeyDown={onEntriesKeyDown}>
          {entries.map((e) => (
            <EntryRow
              key={e.id}
              entry={e}
              kb={kb}
              listId={id}
              onToggleRead={toggleRead}
              isStop={e.id === stopId}
              onNote={(eid, note) =>
                updateNote(eid, note).catch((err: unknown) => {
                  failed(err);
                  throw err;
                })
              }
              onMoveBy={(eid, d) => void moveBy(eid, d)}
              onDropBefore={(dragged, target) =>
                void moveBefore(dragged, target)
              }
              onRemove={(eid) => void onRemove(eid)}
              onDragState={setDragging}
            />
          ))}
        </ol>
      )}

      {!isMobile && (
        <footer className="kb-listd__foot">
          <span className="kb-listd__export-lbl">export:</span>
          <a href={listExportUrl(kb, id, "md")} download className="kb-listd__export">
            markdown
          </a>
          <a href={listExportUrl(kb, id, "json")} download className="kb-listd__export">
            json
          </a>
          <button
            type="button"
            className="kb-listd__export"
            disabled={shareBusy}
            onClick={onShare}
          >
            {shareBusy ? "sharing…" : "Share (.zip)"}
          </button>
        </footer>
      )}
      {ebookOpen && <EbookModal source={{ kb, list: id }} onClose={() => setEbookOpen(false)} />}
    </div>
  );
}
