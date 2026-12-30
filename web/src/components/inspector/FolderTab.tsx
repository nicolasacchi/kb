import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { Link, useNavigate, useSearchParams } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { rovingIndex, rovingStop } from "@kb/ui/rowKeys";
import { PanelRows, PanelSection } from "@kb/ui/SidePanel";
import type { DocSummary } from "../../api/client";
import type { useSessionDetail } from "../../hooks/useSessions";
import { artifactHref } from "../../lib/artifactHref";
import { folderIndexNote } from "../../lib/folderIndexNote";
import type { ChildFolder } from "../../lib/folderTree";
import { galleryUrl } from "../../lib/galleryUrl";
import { parseSiblingSort, siblingComparator, siblingDateUnix, type SiblingSortKey } from "../../lib/siblingSort";
import { compactDate } from "../../lib/time";
import MoveArtifactModal from "../MoveArtifactModal";
import ReadingChip from "../ReadingChip";
import SessionGap, { type SessionAnswer } from "./SessionGap";

// Same shape detail.tsx builds for the descendants list — kept as a
// structural prop so the tab doesn't need to reach into the route's lifecycle.
// `subPath` is precomputed by the route so nested rows can render their
// `extra/` prefix without re-deriving it here.
export type FolderEntry = {
  id: string;
  sourceRelative: string;
  title: string;
  filename: string;
  subPath: string;
  folder: string;
  isCurrent: boolean;
  mtime: number | null;
  indexed: number | null;
  /** fs birth time when available (btime-less FS leaves this unset). */
  created?: number;
  /** v0.33 Y2 — first_indexed_unix; stable mid-chain for "created" sort. */
  firstIndexed?: number;
  progress?: { pct: number; isDone: boolean };
};

type FolderPrefs = { sort: SiblingSortKey; includeSubfolders: boolean };
const PREFS_KEY = "kb:siblings";
const DEFAULT_PREFS: FolderPrefs = { sort: "updated", includeSubfolders: false };

function readPrefs(): FolderPrefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return DEFAULT_PREFS;
    const parsed = JSON.parse(raw) as Partial<FolderPrefs>;
    return {
      sort: parseSiblingSort(parsed.sort),
      includeSubfolders: parsed.includeSubfolders === true,
    };
  } catch {
    return DEFAULT_PREFS;
  }
}

/// The folder of the open document: which one, what can be done with it, and
/// its files. One may walk to other folders here; the document stays open.
export default function FolderTab({
  kb,
  doc,
  descendants,
  folderCwd,
  onFolderCwd,
  childFolders = [],
}: {
  kb: string;
  doc: DocSummary;
  /** The files of `folderCwd` and below it; undefined until they are known. */
  descendants?: FolderEntry[];
  /** The folder looked at, and the way to another one: the route's. */
  folderCwd?: string;
  /** Absent for the second of two documents: the folder is the first one's. */
  onFolderCwd?: (path: string) => void;
  childFolders?: ChildFolder[];
}) {
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const [moving, setMoving] = useState(false);
  const [prefs, setPrefs] = useState(readPrefs);
  const change = (patch: Partial<FolderPrefs>) => {
    const next = { ...prefs, ...patch };
    setPrefs(next);
    try {
      localStorage.setItem(PREFS_KEY, JSON.stringify(next));
    } catch {
      /* kept for this session only */
    }
  };
  const cwd = folderCwd ?? doc.folder;
  // The route's list holds the folder and all below it.
  const direct = useMemo(() => descendants?.filter((d) => d.folder === cwd) ?? [], [descendants, cwd]);
  const rows = useMemo(
    () =>
      [...(prefs.includeSubfolders ? (descendants ?? []) : direct)].sort(siblingComparator(prefs.sort)),
    [descendants, direct, prefs],
  );
  const note = useMemo(
    () =>
      folderIndexNote(
        direct.map((d) => ({ source_relative: d.sourceRelative, title: d.title, id: d.id })),
        cwd,
      ),
    [direct, cwd],
  );
  // Going to another folder replaces what was pressed: the keyboard goes on from
  // the first row of what opened.
  const entering = useRef(false);
  if (!onFolderCwd) {
    return <p className="kb-panel__hint">Click the left document to browse its folder.</p>;
  }
  const at = rows.findIndex((r) => r.id === doc.id) + 1;
  return (
    <PanelSection
      title={
        <>
          Folder
          {at > 0 && (
            <span className="kb-pinsp__folder-pos">
              , {at} of {rows.length}
            </span>
          )}
        </>
      }
    >
      <FolderPath cwd={cwd} onFolderCwd={onFolderCwd} />
      <div className="kb-panel__tools">
        <button type="button" className="kb-panel__btn" data-kb-act="move-artifact" onClick={() => setMoving(true)}>
          Move or rename
        </button>
        <Link className="kb-panel__btn" to={cwd ? galleryUrl(kb, { folder: cwd }) : galleryUrl(kb)}>
          Open in Library
        </Link>
        {note && (
          <Link
            className="kb-panel__btn"
            to={artifactHref(kb, note.source_relative)}
            title={note.title || undefined}
            data-kb-act="folder-note"
          >
            Folder note
          </Link>
        )}
        {cwd !== doc.folder && (
          <button
            type="button"
            className="kb-panel__btn"
            onClick={() => {
              entering.current = true;
              onFolderCwd(doc.folder);
            }}
          >
            Back to this file's folder
          </button>
        )}
      </div>
      {moving && (
        <MoveArtifactModal
          kb={kb}
          artifactId={doc.id}
          sourceRel={doc.source_relative}
          onClose={() => setMoving(false)}
          onMoved={(newRel) => {
            let href = artifactHref(kb, newRel);
            const view = searchParams.get("view");
            if (view === "immersive" || view === "folio") {
              href += `${href.includes("?") ? "&" : "?"}view=${view}`;
            }
            // Replace: the old address leads nowhere, so Back must not reach it.
            navigate(href, { replace: true });
          }}
        />
      )}
      <div className="kb-panel__tools">
        <select
          className="kb-panel__field kb-pinsp__folder-sort"
          value={prefs.sort}
          onChange={(e) => change({ sort: parseSiblingSort(e.target.value) })}
          aria-label="sort folder list"
        >
          <option value="updated">Last changed</option>
          <option value="created">Created</option>
          <option value="name">File name</option>
          <option value="title">Title</option>
        </select>
        <label className="kb-pinsp__folder-toggle">
          <input
            type="checkbox"
            checked={prefs.includeSubfolders}
            onChange={(e) => change({ includeSubfolders: e.target.checked })}
          />
          Include subfolders
        </label>
      </div>
      <FolderList
        kb={kb}
        docId={doc.id}
        cwd={cwd}
        subfolders={childFolders}
        rows={rows}
        sort={prefs.sort}
        loaded={descendants !== undefined}
        entering={entering}
        onFolderCwd={onFolderCwd}
      />
    </PanelSection>
  );
}

/// Where the list is; a press on a part of the path goes there. Not the
/// Library's links (FolderCrumbLinks): this walks inside the panel.
function FolderPath({ cwd, onFolderCwd }: { cwd: string; onFolderCwd: (path: string) => void }) {
  const segs = cwd.split("/").filter(Boolean);
  const steps = [
    { name: "(root)", path: "" },
    ...segs.map((name, i) => ({ name, path: segs.slice(0, i + 1).join("/") })),
  ];
  return (
    <nav className="kb-pinsp__folder-crumbs" aria-label="folder location">
      {steps.map((s, i) => (
        <span key={s.path}>
          {i > 0 && <span aria-hidden="true">/</span>}
          <button
            type="button"
            className="kb-pinsp__link"
            aria-current={s.path === cwd ? "location" : undefined}
            onClick={() => onFolderCwd(s.path)}
          >
            {s.name}
          </button>
        </span>
      ))}
    </nav>
  );
}

/// The Folder browser's rows: subfolders, then files. One Tab stop (the row
/// with focus, else the open document), the arrows move inside it.
function FolderList({
  kb,
  docId,
  cwd,
  subfolders,
  rows,
  sort,
  loaded,
  entering,
  onFolderCwd,
}: {
  kb: string;
  docId: string;
  cwd: string;
  subfolders: readonly ChildFolder[];
  rows: readonly FolderEntry[];
  sort: SiblingSortKey;
  /** The folder's files are known (an empty state before that would be a guess). */
  loaded: boolean;
  /** Set by who changes the folder; the first row then takes the focus. */
  entering: { current: boolean };
  onFolderCwd: (path: string) => void;
}) {
  const listRef = useRef<HTMLDivElement | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const ids = useMemo(
    () => [...subfolders.map((sf) => `dir:${sf.path}`), ...rows.map((r) => r.id)],
    [subfolders, rows],
  );
  const stop = rovingStop(ids, focusId, docId);
  useEffect(() => {
    if (!entering.current || !loaded) return;
    entering.current = false;
    listRef.current?.querySelector<HTMLElement>(".kb-pinsp__folder-row")?.focus();
  }, [cwd, loaded, ids, entering]);

  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    const els = [...e.currentTarget.querySelectorAll<HTMLElement>(".kb-pinsp__folder-row")];
    const next = rovingIndex(e.key, els.findIndex((el) => el === document.activeElement), els.length);
    if (next === null) return;
    e.preventDefault();
    e.stopPropagation();
    els[next]?.focus();
  };
  const rowProps = (id: string) => ({
    tabIndex: id === stop ? 0 : -1,
    onFocus: () => setFocusId(id),
  });

  return (
    <div
      ref={listRef}
      className="kb-pinsp__folder-list"
      onKeyDown={onKeyDown}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) setFocusId(null);
      }}
    >
      {subfolders.map((sf) => (
        <button
          key={sf.path}
          type="button"
          className="kb-pinsp__folder-row kb-pinsp__folder-row--dir"
          onClick={() => {
            entering.current = true;
            onFolderCwd(sf.path);
          }}
          title={sf.path}
          {...rowProps(`dir:${sf.path}`)}
        >
          <span className="kb-pinsp__folder-text">
            <span className="kb-pinsp__folder-name">
              <Icon.Folder aria-hidden="true" />
              {sf.name}
            </span>
          </span>
          <span className="kb-pinsp__folder-aside">
            <span className="kb-pinsp__folder-count">{sf.count === 1 ? "1 file" : `${sf.count} files`}</span>
          </span>
        </button>
      ))}
      {!loaded && <LoadingRows rows={4} rowHeight="32px" label="Loading the folder" />}
      {rows.map((row) => {
        const isCurrent = row.id === docId;
        const nested = row.folder !== cwd;
        const subPrefix = nested
          ? row.subPath.slice(0, row.subPath.length - row.filename.length)
          : "";
        const dateUnix = siblingDateUnix(row, sort);
        const dateLabel = dateUnix != null ? compactDate(dateUnix) : null;
        return (
          <Link
            key={row.id}
            to={artifactHref(kb, row.sourceRelative)}
            className={`kb-pinsp__folder-row${isCurrent ? " is-current" : ""}${nested ? " kb-pinsp__folder-row--nested" : ""}`}
            title={row.title || row.filename}
            aria-current={isCurrent ? "page" : undefined}
            {...rowProps(row.id)}
          >
            <span className="kb-pinsp__folder-text">
              <span className="kb-pinsp__folder-name">
                {subPrefix && (
                  <span className="kb-pinsp__folder-prefix">{subPrefix}</span>
                )}
                {row.filename}
              </span>
              {row.title && row.title !== row.filename && (
                <span className="kb-pinsp__folder-title">{row.title}</span>
              )}
            </span>
            <span className="kb-pinsp__folder-aside">
              {dateLabel && (
                <span className="kb-pinsp__folder-date">{dateLabel}</span>
              )}
              {row.progress && (
                <span className="kb-pinsp__folder-chip">
                  <ReadingChip
                    pct={row.progress.pct}
                    isDone={row.progress.isDone}
                    compact
                  />
                </span>
              )}
            </span>
          </Link>
        );
      })}
      {loaded && rows.length === 0 && (
        <p className="kb-panel__hint">
          {subfolders.length > 0 ? "No files here." : "This folder is empty."}
        </p>
      )}
    </div>
  );
}

/// The same tab on the record of a session: what that session did. Its folder
/// would only list other records.
export function SessionWork({ detail, answer }: { detail: ReturnType<typeof useSessionDetail>; answer: SessionAnswer }) {
  const { decisions, commits, research, files } = detail;
  if (answer.is !== "here") return <SessionGap answer={answer} />;
  const edited = files.filter((f) => f.action !== "read");
  const parts: { title: string; what: string; rows: React.ReactNode[] }[] = [
    {
      title: "Commits",
      what: "commits",
      rows: commits.map((c) => (
        <>
          {c.sha && <code>{c.sha}</code>} {c.subject ?? c.kind}
        </>
      )),
    },
    { title: "Decisions", what: "decisions", rows: decisions.map((d) => (d.kind === "plan" ? "Plan approved" : d.prompt)) },
    { title: "Files edited", what: "files", rows: edited.map((f) => <code>{f.basename}</code>) },
    { title: "Research", what: "searches", rows: research.map((r) => `${r.kind}: ${r.query}`) },
  ].filter((p) => p.rows.length > 0);
  if (parts.length === 0) {
    return <p className="kb-panel__hint">No commit, decision or edited file is known from this session.</p>;
  }
  return (
    <>
      {parts.map((p) => (
        <PanelSection key={p.title} title={p.title} note={p.rows.length}>
          <PanelRows
            items={p.rows}
            what={p.what}
            row={(row, i) => (
              <li key={i} className="kb-panel__row kb-panel__name">
                {row}
              </li>
            )}
          />
        </PanelSection>
      ))}
    </>
  );
}
