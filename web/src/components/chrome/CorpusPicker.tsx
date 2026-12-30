import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { loadRecentKbs } from "../../api/prefs";
import { useKbs } from "../../hooks/useKbs";
import { useSwitchCorpus } from "../../hooks/useSwitchCorpus";
import { kindOf, memoryHref, type CorpusRow } from "../../lib/corpora";
import { corpusGroups, isEmptyCorpus, matchCorpora, type MenuCorpus } from "../../lib/corpusGroups";
import { useProjectHere } from "../../lib/projectHere";

/// Where the memories or the sessions of a corpus are read.
function elsewhereHref(row: CorpusRow): string {
  return kindOf(row) === "sessions" ? "/sessions" : memoryHref(row);
}

type Section = { title: string; rows: MenuCorpus[]; elsewhere?: boolean };

/// The list behind the corpus pill: a search field, the corpora of the project
/// the person comes from, the last corpora used, the ones that still receive documents, and one closed row for the others. One
/// component for the computer popover and the phone sheet, so both say the same.
///
/// The field keeps the keyboard (a combobox): the arrows move the row it points
/// at, Enter opens it, and only the keys used here are stopped. Not the shared
/// `@kb/ui/Menu`, whose contract gives every letter to the app's shortcuts.
export default function CorpusPicker({
  current,
  autoFocus,
  onClose,
}: {
  /// The corpus the page is about; null where there is none (Memory, Worklog).
  current: string | null;
  /// Put the keyboard in the field. Not on a phone: the on-screen keyboard would cover the list.
  autoFocus: boolean;
  /// Close; a pick closes as well.
  onClose: () => void;
}) {
  // Read again when the last answer is older than a minute, for the counts and "paused".
  const { data: kbs } = useKbs({ revalidateAfterMs: 60_000 });
  const navigate = useNavigate();
  const switchCorpus = useSwitchCorpus();
  const [text, setText] = useState("");
  const [showMore, setShowMore] = useState(false);
  // The highlighted row by name, so it stays when the list is read again. Null = the first row.
  const [at, setAt] = useState<string | null>(null);
  const [opened] = useState(() => ({ recent: loadRecentKbs(), now: Date.now() / 1000 }));
  const field = useRef<HTMLInputElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const listId = useId();
  const here = useProjectHere();

  const groups = useMemo(
    () => corpusGroups<MenuCorpus>(kbs ?? [], opened.recent, opened.now, here.corpora),
    [kbs, opened, here.corpora],
  );
  const typed = text.trim() !== "";
  const first = [...groups.here, ...groups.recent, ...groups.active];
  // Nothing to show before the closed row: then it is not closed.
  const moreOpen = showMore || first.length === 0;
  const all: Section[] = typed
    ? [
        { title: "Corpora", rows: matchCorpora([...first, ...groups.more], text) },
        { title: "Not documents", rows: matchCorpora(groups.elsewhere, text), elsewhere: true },
      ]
    : [
        { title: `This project: ${here.label}`, rows: groups.here },
        { title: "Recent", rows: groups.recent },
        { title: groups.small ? "All" : "Active", rows: groups.active },
        { title: "More", rows: moreOpen ? groups.more : [] },
      ];
  const sections = all.filter((s) => s.rows.length > 0);
  const rows = sections.flatMap((s) => s.rows.map((row) => ({ row, elsewhere: s.elsewhere === true })));
  const cursor = Math.max(0, rows.findIndex((r) => r.row.name === at));
  const rowId = (i: number) => `${listId}-${i}`;

  useEffect(() => {
    if (autoFocus) field.current?.focus();
  }, [autoFocus]);
  // Bring the highlighted row along; the first one brings its heading back too.
  useEffect(() => {
    if (at === null) return;
    document.getElementById(`${listId}-${cursor}`)?.scrollIntoView?.({ block: "nearest" });
    if (cursor === 0 && scroller.current) scroller.current.scrollTop = 0;
  }, [at, cursor, listId]);

  const open = (r: { row: MenuCorpus; elsewhere: boolean }) => {
    onClose();
    if (r.elsewhere) navigate(elsewhereHref(r.row));
    else switchCorpus(r.row.name);
  };

  const onKeyDown = (e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onClose();
      return;
    }
    // The rest belongs to the field; a button or a link keeps its own keys.
    if (e.target !== field.current || e.nativeEvent.isComposing) return;
    if (e.ctrlKey || e.metaKey || e.altKey || e.shiftKey) return;
    const steps: Record<string, number> = {
      ArrowDown: Math.min(cursor + 1, rows.length - 1),
      ArrowUp: Math.max(cursor - 1, 0),
      Home: 0,
      End: rows.length - 1,
      Enter: cursor,
    };
    if (!Object.hasOwn(steps, e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    const target = rows[steps[e.key]];
    if (!target) return;
    if (e.key === "Enter") open(target);
    else setAt(target.row.name);
  };

  const toggleMore = () => {
    setShowMore(!showMore);
    setAt(showMore ? null : (groups.more[0]?.name ?? null));
    // On the computer the arrows go on from there.
    if (autoFocus) field.current?.focus();
  };

  // An old link may still be about a corpus of memories or sessions. The menu
  // lists places of documents, so it says what this one is and where to read it.
  const about = groups.elsewhere.find((k) => k.name === current);
  const what = about && kindOf(about) === "sessions" ? "sessions" : "memories";

  let base = 0;
  return (
    <div
      className="kb-picker"
      onKeyDown={onKeyDown}
      // A press beside a row (a heading, the scrollbar) must not take the keyboard
      // out of the field: Esc and the arrows would stop working with the menu open.
      onMouseDown={(e) => {
        if (autoFocus && e.target !== field.current) e.preventDefault();
      }}
    >
      {about && (
        <p className="kb-picker__about" data-testid="kb-picker-about">
          <span>{`${about.name} holds ${what}.`}</span>{" "}
          <Link to={elsewhereHref(about)} onClick={onClose}>
            {what === "sessions" ? "Open Sessions" : "Open Memory"}
          </Link>
        </p>
      )}
      <input
        ref={field}
        className="kb-picker__field"
        type="text"
        role="combobox"
        aria-label="Find a corpus"
        placeholder="Find a corpus"
        aria-expanded={rows.length > 0}
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={rows.length > 0 ? rowId(cursor) : undefined}
        autoComplete="off"
        autoCapitalize="none"
        spellCheck={false}
        value={text}
        onChange={(e) => {
          setText(e.target.value);
          setAt(null);
          if (scroller.current) scroller.current.scrollTop = 0;
        }}
      />
      <div className="kb-picker__scroll" ref={scroller}>
        <div id={listId} role="listbox" aria-label="corpora">
          {sections.map((s) => {
            const from = base;
            base += s.rows.length;
            return (
              <div key={s.title} role="group" aria-label={s.title}>
                <div className="kb-picker__heading" aria-hidden="true">
                  {s.title}
                </div>
                {s.rows.map((k, i) => (
                  <Row
                    key={k.name}
                    id={rowId(from + i)}
                    row={k}
                    elsewhere={s.elsewhere === true}
                    checked={!s.elsewhere && k.name === current}
                    highlighted={from + i === cursor}
                    onOpen={() => open({ row: k, elsewhere: s.elsewhere === true })}
                  />
                ))}
              </div>
            );
          })}
        </div>
        {rows.length === 0 && kbs && (
          <p className="kb-picker__none" role="status">
            {typed ? "No corpus with this name" : "No corpus yet"}
          </p>
        )}
        {!typed && groups.more.length > 0 && first.length > 0 && (
          <button
            type="button"
            className="kb-picker__more"
            aria-expanded={showMore}
            aria-controls={listId}
            onClick={toggleMore}
          >
            <Icon.ChevDown aria-hidden />
            {`${groups.more.length} more`}
          </button>
        )}
      </div>
    </div>
  );
}

function Row({
  id,
  row,
  elsewhere,
  checked,
  highlighted,
  onOpen,
}: {
  id: string;
  row: MenuCorpus;
  elsewhere: boolean;
  checked: boolean;
  highlighted: boolean;
  onOpen: () => void;
}) {
  const Check = Icon[iconFor("resolve")];
  const empty = isEmptyCorpus(row);
  const words: ReactNode[] = [];
  if (elsewhere) words.push(kindOf(row) === "sessions" ? "in Sessions" : "in Memory");
  else {
    if (row.paused) words.push("paused");
    if (empty) words.push("empty");
  }
  return (
    <button
      type="button"
      role="option"
      id={id}
      tabIndex={-1}
      aria-selected={checked}
      className={`kb-picker__row${checked ? " is-on" : ""}${highlighted ? " is-at" : ""}`}
      onClick={onOpen}
    >
      <span className="kb-picker__check" aria-hidden="true">
        {checked && <Check />}
      </span>
      <span className="kb-picker__name">{elsewhere ? `${row.name},` : row.name}</span>{" "}
      {words.length > 0 && <span className="kb-picker__word">{words.join(", ")}</span>}{" "}
      {!elsewhere && !empty && row.doc_count !== undefined && (
        <span className="kb-picker__count" title={`${row.doc_count} ${row.doc_count === 1 ? "document" : "documents"}`}>
          {row.doc_count}
        </span>
      )}
    </button>
  );
}
