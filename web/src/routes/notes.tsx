import { useEffect, useMemo, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { ListsTabs } from "../components/nav/SectionTabs";
import LibraryBack from "../components/nav/LibraryBack";
import { Link, useSearchParams } from "react-router-dom";
import { useNotes } from "../hooks/useNotes";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useDocumentKb } from "../hooks/useDocumentKb";
import NoteEditor from "../components/NoteEditor";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";
import { NoteRow } from "../components/NotesPanel";
import type { NoteSummary } from "../api/notes";
import { toast } from "../lib/toast";

// N-track — /notes. Free-standing notes / todo-lists across every kb,
// grouped by kb → folder (the scope notepad pinned first). A kb's name is
// said once, a folder's only when there is one. The list has the
// whole width until a note is open; then it steps aside and the note gets the
// wide column (interactive checkboxes + inline editor).

/** The folders of one kb in the order they are drawn, which is also the order the arrows follow. */
function sortedScopes(folders: Map<string, NoteSummary[]>): [string, NoteSummary[]][] {
  return Array.from(folders.entries()).sort((a, b) => a[0].localeCompare(b[0]));
}

export default function NotesRoute() {
  useDocumentTitle("Notes");
  const { notes, statuses, loading, error, create, whenReadable, refresh } = useNotes();
  const documentKb = useDocumentKb();
  const [params, setParams] = useSearchParams();

  const focus = params.get("focus"); // "<kb>:<id>"
  // Where a new note goes. The list below still shows every note.
  const activeKb = params.get("kb") || documentKb;
  const activeFolder = params.get("folder");

  const [statusFilter, setStatusFilter] = useState<string | null>(null);
  const [text, setText] = useState("");
  // PH2-TRIAGE-A - phone only: the filter input expands from a Search icon, and an opened note's editor (it sits
  // under the whole list in the single-column layout) is scrolled into view with a way back to the list.
  const isMobile = useIsMobile();
  const [searchOpen, setSearchOpen] = useState(false);
  const mainRef = useRef<HTMLElement | null>(null);
  const railRef = useRef<HTMLElement | null>(null);
  const searchShown = searchOpen || text !== "";

  const open = (kb: string, id: string) => {
    const next = new URLSearchParams(params);
    next.set("focus", `${kb}:${id}`);
    setParams(next, { replace: false });
  };

  const visible = useMemo(() => {
    const q = text.trim().toLowerCase();
    return notes.filter((n) => {
      if (statusFilter && (n.status ?? "") !== statusFilter) return false;
      if (q && !`${n.title} ${n.folder}`.toLowerCase().includes(q)) return false;
      return true;
    });
  }, [notes, statusFilter, text]);

  const visibleByScope = useMemo(() => {
    const map = new Map<string, Map<string, NoteSummary[]>>();
    for (const n of visible) {
      let folders = map.get(n.kb);
      if (!folders) {
        folders = new Map();
        map.set(n.kb, folders);
      }
      const list = folders.get(n.folder) ?? [];
      list.push(n);
      folders.set(n.folder, list);
    }
    for (const folders of map.values())
      for (const list of folders.values())
        list.sort((a, b) => {
          if (a.is_notepad !== b.is_notepad) return a.is_notepad ? -1 : 1;
          return (b.updated_at ?? 0) - (a.updated_at ?? 0);
        });
    return map;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [visible]);

  // A new note opens at once, with the caret in its title. It takes a moment
  // to become readable: by then the reader may have opened another note, or
  // left the page, which must not call them back.
  const [startEditing, setStartEditing] = useState<string | null>(null);
  const openRef = useRef<typeof open | null>(open);
  useEffect(() => {
    openRef.current = open;
    return () => {
      openRef.current = null;
    };
  });
  const openNew = async (kb: string, id: string) => {
    try {
      await whenReadable(kb, id);
    } catch {
      toast.info("The note is saved. It will be in the list in a moment.");
      return;
    }
    if (!openRef.current) return;
    setStartEditing(`${kb}:${id}`);
    openRef.current(kb, id);
  };
  const newScope = activeKb && activeFolder ? `${activeKb} / ${activeFolder}` : activeKb;
  const [creating, setCreating] = useState(false);
  const newNote = async () => {
    if (!activeKb || creating) return;
    setCreating(true);
    try {
      const made = await create(activeKb, {
        folder: activeFolder ?? "",
        title: "New note",
        body_md: "- [ ] ",
      });
      await openNew(activeKb, made.id);
    } catch (e) {
      toast.err(`The note was not created: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setCreating(false);
    }
  };
  // `?new=1` (Add → New note) writes one note. The mark leaves the address
  // first, so Back or a reload does not write a second one.
  const wanted = params.get("new") === "1";
  const newRef = useRef(false);
  useEffect(() => {
    if (!wanted) {
      newRef.current = false;
      return;
    }
    if (!activeKb || newRef.current) return;
    newRef.current = true;
    const next = new URLSearchParams(params);
    next.delete("new");
    setParams(next, { replace: true });
    void newNote();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [wanted, activeKb]);

  const [focusKb, focusId] = focus ? focus.split(/:(.+)/) : [null, null];

  // The notes are one tab stop: arrows move between the rows, across the
  // groups. Opening one from here moves the keyboard to it.
  const [rowFocus, setRowFocus] = useState<string | null>(null);
  const rowIds = useMemo(
    () =>
      Array.from(visibleByScope.values()).flatMap((folders) =>
        sortedScopes(folders).flatMap(([, list]) => list.map((n) => `${n.kb}:${n.id}`)),
      ),
    [visibleByScope],
  );
  const stopId = rovingStop(rowIds, rowFocus, focus);
  const onListFocus = (e: FocusEvent<HTMLElement>) => {
    const key = (e.target as HTMLElement).closest<HTMLElement>("[data-note-key]")?.dataset.noteKey;
    if (key) setRowFocus(key);
  };
  const onListKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".kb-note-row"));
    const next = rovingIndex(e.key, rows.indexOf(e.target as HTMLElement), rows.length);
    if (next === null) return;
    e.preventDefault();
    rows[next]?.focus();
  };
  const openedHere = useRef<string | null>(null);
  const openFromList = (kb: string, id: string) => {
    setStartEditing(null);
    openedHere.current = `${kb}:${id}`;
    if (focus === openedHere.current) railRef.current?.focus({ preventScroll: true });
    else open(kb, id);
  };
  useEffect(() => {
    if (!focus || openedHere.current !== focus) return;
    openedHere.current = null;
    railRef.current?.focus({ preventScroll: true });
  }, [focus]);
  // Escape leaves the note for its row, unless something is being typed.
  const onRailKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    const at = e.target as HTMLElement;
    if (e.key !== "Escape" || e.defaultPrevented || at.matches("input, textarea, [contenteditable='true']")) return;
    mainRef.current?.querySelector<HTMLElement>('.kb-note-row[aria-current="true"]')?.focus();
  };

  const openedKey = isMobile && focusKb && focusId ? `${focusKb}:${focusId}` : null;
  useEffect(() => {
    if (!openedKey) return;
    railRef.current?.scrollIntoView?.({ block: "start" });
  }, [openedKey]);
  const backToList = () => {
    const next = new URLSearchParams(params);
    next.delete("focus");
    setParams(next, { replace: true });
    mainRef.current?.scrollIntoView?.({ block: "start" });
  };

  return (
    <div className="kb-page kb-notes" data-testid="notes-view">
      <LibraryBack />
      <ListsTabs />
      {isMobile ? (
        <header className="kb-notes__head kb-notes__head--phone">
          <h1 className="kb-notes__title">Notes</h1>
          <div className="kb-notes__filters" role="group" aria-label="status filter" hidden={statuses.length === 0}>
            <button
              type="button"
              aria-pressed={statusFilter === null}
              className={`kb-notes__chip ${statusFilter === null ? "is-on" : ""}`}
              onClick={() => setStatusFilter(null)}
            >
              all
            </button>
            {statuses.map((s) => (
              <button
                key={s}
                type="button"
                aria-pressed={statusFilter === s}
                className={`kb-notes__chip ${statusFilter === s ? "is-on" : ""}`}
                onClick={() => setStatusFilter((cur) => (cur === s ? null : s))}
              >
                {s}
              </button>
            ))}
          </div>
          <IconBtn
            label={searchShown ? "close search" : "Search notes"}
            icon={searchShown ? <Icon.X aria-hidden="true" /> : <Icon.Search aria-hidden="true" />}
            testId="notes-filter-toggle"
            className="kb-triage-ibtn"
            aria-expanded={searchShown}
            onClick={() => {
              if (searchShown) {
                setText("");
                setSearchOpen(false);
              } else setSearchOpen(true);
            }}
          />
          <IconBtn
            label="New note"
            icon={<Icon.Plus aria-hidden="true" />}
            testId="notes-new"
            className="kb-notes__new kb-triage-ibtn"
            disabled={!activeKb || creating}
            titleText={newScope ? `new note in ${newScope}` : "no kb"}
            onClick={newNote}
          />
          {searchShown && (
            <input
              type="search"
              className="kb-notes__search"
              placeholder="Search notes…"
              aria-label="Search notes"
              value={text}
              autoFocus
              onChange={(e) => setText(e.target.value)}
            />
          )}
        </header>
      ) : (
        <header className="kb-notes__head">
          <h1 className="kb-notes__title">Notes</h1>
          <div className="kb-notes__filters" role="group" aria-label="status filter" hidden={statuses.length === 0}>
            <button
              type="button"
              aria-pressed={statusFilter === null}
              className={`kb-notes__chip ${statusFilter === null ? "is-on" : ""}`}
              onClick={() => setStatusFilter(null)}
            >
              all
            </button>
            {statuses.map((s) => (
              <button
                key={s}
                type="button"
                aria-pressed={statusFilter === s}
                className={`kb-notes__chip ${statusFilter === s ? "is-on" : ""}`}
                onClick={() => setStatusFilter((cur) => (cur === s ? null : s))}
              >
                {s}
              </button>
            ))}
          </div>
          <input
            type="search"
            className="kb-notes__search"
            placeholder="Search notes…"
            aria-label="Search notes"
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <button
            type="button"
            className="kb-notes__new"
            onClick={newNote}
            disabled={!activeKb || creating}
            title={newScope ? `new note in ${newScope}` : "no kb"}
          >
            New note
          </button>
        </header>
      )}

      <div className={`kb-notes__body ${focusKb && focusId ? "kb-notes__body--open" : ""}`}>
        <section
          className="kb-notes__main"
          ref={mainRef}
          aria-label="notes"
          onFocus={onListFocus}
          onKeyDown={onListKeyDown}
        >
          {loading && <LoadingRows rows={6} rowHeight="34px" label="Loading notes" />}
          {error && (
            <StateCard
              kind="degraded"
              title="The notes could not be loaded"
              reason={error}
              actions={[{ label: "Try again", onClick: refresh }]}
            />
          )}
          {!loading && !error && visible.length === 0 &&
            (notes.length > 0 ? (
              <StateCard
                kind="empty"
                icon={<Icon.Note />}
                title="No note matches"
                reason={`${notes.length} ${notes.length === 1 ? "note is" : "notes are"} hidden by the search.`}
                actions={[
                  {
                    label: "Show all notes",
                    onClick: () => {
                      setText("");
                      setStatusFilter(null);
                    },
                  },
                ]}
              />
            ) : (
              <StateCard
                kind="empty"
                icon={<Icon.Note />}
                title="No notes yet"
                reason={`A note is a short text of your own. Start one ${isMobile ? "with the plus above" : "with New note above"}.`}
                cli="kb notes new"
              />
            ))}
          {Array.from(visibleByScope.entries()).map(([kb, folders]) => (
            <div key={kb} className="kb-notes__kb">
              <h2 className="kb-notes__kb-head">{kb}</h2>
              {sortedScopes(folders).map(([folder, list]) => (
                <div key={folder} className="kb-notes__scope">
                  {folder !== "" && <h3 className="kb-notes__scope-head">{folder}</h3>}
                  <ul className="kb-notes__list">
                    {list.map((n) => {
                      const key = `${n.kb}:${n.id}`;
                      return (
                        <li key={n.id} data-note-key={key}>
                          <NoteRow
                            note={n}
                            onOpen={() => openFromList(n.kb, n.id)}
                            current={key === focus}
                            tabIndex={key === stopId ? 0 : -1}
                          />
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ))}
            </div>
          ))}
          {/* The other notes: the private ones made on a document. Never a count of them (#6). */}
          {!loading && (
            <Link className="kb-notes__private" to="/review-notes">
              Private notes on documents
            </Link>
          )}
        </section>

        {focusKb && focusId && (
          <aside
            className="kb-notes__rail"
            ref={railRef}
            tabIndex={-1}
            aria-label="open note"
            onKeyDown={onRailKeyDown}
          >
            {isMobile && (
              <button type="button" className="kb-notes__back" data-testid="notes-back" onClick={backToList}>
                <Icon.ArrowLeft aria-hidden="true" /> All notes
              </button>
            )}
            <NoteEditor
              key={focus}
              kb={focusKb}
              id={focusId}
              startEditing={startEditing === focus}
              onDeleted={() => {
                const next = new URLSearchParams(params);
                next.delete("focus");
                setParams(next, { replace: true });
              }}
            />
          </aside>
        )}
      </div>
    </div>
  );
}
