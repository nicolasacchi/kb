// V76-R2b — ONE tree for the review Files tab and the diff map column.
//
// The component renders rows it did not compute: `buildStatusSections`
// (lib/reviewFileTree.ts) is the projection; this file is the renderer
// (kbc-tree/1). Click/Enter on a FILE is `onPick` (the parent decides
// whether that expands an inline diff or opens the full-page center).
// Click on a FOLDER toggles collapse. Kind icons come from the cached
// syntax/1 registry (`useSyntax`); a generic file glyph is the fallback.

import {
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type MutableRefObject,
  type ReactNode,
} from "react";
import type { ReviewFileRow, ReviewRiskFile, SyntaxRowOut } from "../../api/types";
import { Icon } from "../iconSet";
import RiskBadge from "./RiskBadge";
import {
  buildStatusSections,
  countsText,
  fileIconKind,
  flattenTree,
  flattenVisible,
  langIdFromSyntax,
  middleTruncate,
  type FileStatusKind,
  type FileTreeFolderNode,
  type FileTreeNode,
  type StatusSection,
} from "../../lib/reviewFileTree";
import { mapRowTitle, type MapRowState } from "../../lib/reviewMapColumn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { rovingStop } from "@kb/ui/rowKeys";

const PATH_BUDGET = 28;

export interface ReviewFileTreeProps {
  files: readonly ReviewFileRow[];
  stateByPath?: ReadonlyMap<string, MapRowState>;
  currentPath: string;
  syntaxRows?: readonly SyntaxRowOut[] | null;
  onPick: (path: string) => void;
  /// Files-tab attrs (`data-kbc-review-file-row`) vs map attrs
  /// (`data-kbc-rdiff-map-row`). Both may be set. V80-F1 adds `"drawer"`
  /// (`data-kbc-rdiff-drawer-file`) for the full-page diff's mobile Files
  /// drawer — the mobile twin of `"map"`, never combined with it.
  rowAttr?: "map" | "files" | "both" | "drawer";
  /// Optional body under the currently-open Files-tab row (inline diff).
  expandedPath?: string | null;
  expandedContent?: ReactNode;
  /// Imperative handle the route uses for `g f` / `z f` / `z m`.
  treeRef?: MutableRefObject<ReviewFileTreeHandle | null>;
  /// Files-tab only: B2 risk badges, one per file (null → "—", never 0).
  riskAvailable?: boolean;
  riskByPath?: ReadonlyMap<string, ReviewRiskFile>;
  onToggleViewed?: (file: ReviewFileRow) => void;
  /// V80-M1 — "Changed (N) | All files". Defaults to `"changed"`, which is
  /// byte-identical to every pre-V80 caller (`FilesPanel`, the diff map
  /// column when the operator has not toggled it): the status-sectioned
  /// render below is completely untouched.
  mode?: "changed" | "all";
  /// V80-M1 — the ALL-mode tree (`lib/reviewFileTree.ts`'s
  /// `buildAllFilesTree`, built by the caller — this component computes
  /// nothing about it, same kbc-tree/1 "renders rows it did not compute"
  /// rule the status-sectioned tree already follows). `null`/absent while
  /// `mode === "all"` renders an honest "loading" line rather than an
  /// empty tree that looks like zero files.
  allTree?: readonly FileTreeNode[] | null;
  /// V80-M1 — which paths in `allTree` are REAL `files_changed` rows (as
  /// opposed to a synthetic `status: ""` placeholder) — `renderFile` shows
  /// the status/stats chip only for these, "plain" for everything else.
  changedPaths?: ReadonlySet<string>;
}

export interface ReviewFileTreeHandle {
  focus: () => void;
  toggleFocusedFolder: () => void;
  collapseAllFolders: () => void;
}

function Chip({
  cls,
  label,
  title,
  attr,
}: {
  cls: string;
  label: ReactNode;
  title: string;
  attr?: Record<string, string>;
}) {
  return (
    <span className={`kbc-rmap__chip ${cls}`} title={title} {...attr}>
      {label}
    </span>
  );
}

/// V80-F1 — real icons, never a 2-letter mark. `fileIconKind` (lib/
/// reviewFileTree.ts) is the ONE mapping; this just switches on its
/// result. Unknown/no-lang rows get the plain file icon.
const FILE_ICON_BY_KIND = {
  doc: Icon.Note,
  shell: Icon.Terminal,
  config: Icon.Grid,
  generic: Icon.File,
} as const;

function FileKindIcon({ lang }: { lang: string | null }) {
  const IconComp = FILE_ICON_BY_KIND[fileIconKind(lang)];
  return (
    <span className="kbc-ftree__kind" data-kbc-file-kind={lang ?? "generic"} title={lang ?? "unknown type"}>
      <IconComp aria-hidden />
    </span>
  );
}

export default function ReviewFileTree({
  files,
  stateByPath,
  currentPath,
  syntaxRows,
  onPick,
  rowAttr = "map",
  expandedPath,
  expandedContent,
  treeRef,
  riskAvailable,
  riskByPath,
  onToggleViewed,
  mode = "changed",
  allTree,
  changedPaths,
}: ReviewFileTreeProps) {
  const sections = useMemo(
    () => (mode === "all" ? [] : buildStatusSections(files)),
    [mode, files],
  );
  const [collapsedSections, setCollapsedSections] = useState<Set<FileStatusKind>>(() => new Set());
  const [collapsedFolders, setCollapsedFolders] = useState<Set<string>>(() => new Set());
  const [treeCursor, setTreeCursor] = useState<string | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const currentRef = useRef<HTMLDivElement | null>(null);

  // V80-M1 — keyboard nav (`onTreeKey`/`toggleFocusedFolder`/
  // `collapseAllFolders` below) walks `visible` regardless of which mode
  // built it, so `g f`/`z f`/`z m` stay the SAME code path in both modes.
  // The `status` a mode="all" row carries is a filler (`toggleFolder`'s own
  // `_status` param is unused — collapse state keys on path only); nothing
  // reads it meaningfully outside `changed` mode's per-section rendering.
  const visible = useMemo(
    () =>
      mode === "all"
        ? flattenTree(allTree ?? [], collapsedFolders).map((r) => ({
            ...r,
            status: "modified" as FileStatusKind,
          }))
        : flattenVisible(sections, collapsedFolders, collapsedSections),
    [mode, allTree, sections, collapsedFolders, collapsedSections],
  );

  // The tree is ONE tab stop: the row the keyboard is on, else the current file, else the first row. A folder
  // can stand in two status sections, so a row's id carries its section.
  const ids = visible.map((r) => `${r.status}:${r.key}`);
  const currentAt = visible.findIndex((r) => r.node.kind === "file" && r.node.path === currentPath);
  const stop = rovingStop(ids, treeCursor, currentAt >= 0 ? ids[currentAt] : null);

  function focusRow(id: string | null) {
    if (id === null) return;
    setTreeCursor(id);
    rootRef.current?.querySelector<HTMLElement>(`[data-kbc-ftree-id="${CSS.escape(id)}"]`)?.focus();
  }

  useEffect(() => {
    setTreeCursor(null);
    currentRef.current?.scrollIntoView({ block: "nearest" });
  }, [currentPath]);

  function toggleSection(s: FileStatusKind) {
    setCollapsedSections((prev) => {
      const next = new Set(prev);
      if (next.has(s)) next.delete(s);
      else next.add(s);
      return next;
    });
  }
  function toggleFolder(_status: FileStatusKind, path: string) {
    setCollapsedFolders((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }
  function folderCollapsed(_status: FileStatusKind, path: string): boolean {
    return collapsedFolders.has(path);
  }

  function collapseAllFolders() {
    const keys = new Set<string>();
    const rows =
      mode === "all"
        ? flattenTree(allTree ?? [], new Set())
        : flattenVisible(sections, new Set(), collapsedSections);
    for (const row of rows) {
      if (row.node.kind === "folder") keys.add(row.node.path);
    }
    setCollapsedFolders(keys);
  }

  function toggleFocusedFolder() {
    const row = visible[ids.indexOf(stop ?? "")];
    if (!row) return;
    if (row.node.kind === "folder") toggleFolder(row.status, row.node.path);
    else {
      const slash = row.node.path.lastIndexOf("/");
      if (slash > 0) toggleFolder(row.status, row.node.path.slice(0, slash));
    }
  }

  useEffect(() => {
    if (!treeRef) return;
    const handle: ReviewFileTreeHandle = {
      focus: () => focusRow(stop),
      toggleFocusedFolder,
      collapseAllFolders,
    };
    treeRef.current = handle;
    return () => {
      treeRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [treeRef, visible, stop, sections, collapsedSections]);

  function onTreeKey(e: KeyboardEvent<HTMLDivElement>) {
    // Tree navigation ONLY for keys that originate on the tree itself or
    // one of its rows. The Files tab mounts the inline diff (composer,
    // CM6 suggestion editor) UNDER the picked row as `expandedContent`,
    // so every keystroke typed there bubbles here — and an `Enter` that
    // re-picked the file remounted the editor mid-edit (suggestions.spec).
    const target = e.target as HTMLElement | null;
    if (target && target !== e.currentTarget && !target.closest(".kbc-ftree__row")) return;
    if (target && (target.isContentEditable || target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;
    // The attention badge opens and closes on its own keys.
    if (target?.closest("details")) return;
    const keys = new Set(["j", "k", "ArrowDown", "ArrowUp", "h", "l", "Enter", "ArrowLeft", "ArrowRight"]);
    if (!keys.has(e.key)) return;
    e.preventDefault();
    e.stopPropagation();
    const idx = Math.max(0, ids.indexOf(stop ?? ""));
    if (e.key === "j" || e.key === "ArrowDown") {
      focusRow(ids[Math.min(ids.length - 1, idx + 1)] ?? null);
      return;
    }
    if (e.key === "k" || e.key === "ArrowUp") {
      focusRow(ids[Math.max(0, idx - 1)] ?? null);
      return;
    }
    const row = visible[idx];
    if (!row) return;
    if (e.key === "Enter") {
      if (row.node.kind === "file") onPick(row.node.path);
      else toggleFolder(row.status, row.node.path);
      return;
    }
    if (e.key === "h" || e.key === "ArrowLeft") {
      if (row.node.kind === "folder" && !folderCollapsed(row.status, row.node.path)) {
        toggleFolder(row.status, row.node.path);
      }
      return;
    }
    if (e.key === "l" || e.key === "ArrowRight") {
      if (row.node.kind === "folder" && folderCollapsed(row.status, row.node.path)) {
        toggleFolder(row.status, row.node.path);
      } else if (row.node.kind === "file") onPick(row.node.path);
    }
  }

  function fileRowAttrs(path: string, current: boolean): Record<string, string | undefined> {
    const attrs: Record<string, string | undefined> = {};
    if (rowAttr === "map" || rowAttr === "both") {
      attrs["data-kbc-rdiff-map-row"] = path;
      if (current) attrs["data-kbc-rdiff-map-current"] = "1";
    }
    if (rowAttr === "files" || rowAttr === "both") {
      attrs["data-kbc-review-file-row"] = path;
    }
    if (rowAttr === "drawer") {
      attrs["data-kbc-rdiff-drawer-file"] = path;
    }
    return attrs;
  }

  function renderFolder(node: FileTreeFolderNode, depth: number, status: FileStatusKind) {
    const collapsed = folderCollapsed(status, node.path);
    const id = `${status}:dir:${node.path}`;
    return (
      <li key={`dir:${status}:${node.path}`}>
        <button
          type="button"
          className={"kbc-ftree__row kbc-ftree__row--folder" + (treeCursor === id ? " is-cursor" : "")}
          tabIndex={stop === id ? 0 : -1}
          data-kbc-ftree-id={id}
          style={{ paddingInlineStart: 8 + depth * 12 }}
          aria-expanded={!collapsed}
          title={`${node.path || "/"} · ${countsText(node.counts)}`}
          onClick={() => {
            setTreeCursor(id);
            toggleFolder(status, node.path);
          }}
          data-kbc-rdiff-map-folder={node.path}
        >
          <span className="kbc-ftree__twist" aria-hidden>
            {collapsed ? <Icon.Chevron /> : <Icon.ChevDown />}
          </span>
          <span className="kbc-ftree__kind" data-kbc-file-kind="folder" title="folder">
            <Icon.Folder />
          </span>
          <span className="kbc-ftree__name kbc-ftree__name--folder">
            <bdi>{node.name}</bdi>
          </span>
          <span className="kbc-ftree__counts">{countsText(node.counts)}</span>
        </button>
        {!collapsed && <ul className="kbc-ftree__list">{node.children.map((c) => renderNode(c, depth + 1, status))}</ul>}
      </li>
    );
  }

  function renderFile(
    file: ReviewFileRow,
    name: string,
    depth: number,
    status: FileStatusKind,
    changed = true,
  ) {
    const st = stateByPath?.get(file.path);
    const id = `${status}:${file.path}`;
    const tabIndex = stop === id ? 0 : -1;
    const current = file.path === currentPath;
    const lang = langIdFromSyntax(file.path, syntaxRows);
    const shown = middleTruncate(name, PATH_BUDGET);
    const title = st ? mapRowTitle(st) : file.path;
    return (
      <li key={file.path}>
        <div
          className={"kbc-review__file" + (rowAttr !== "map" ? "" : "")}
          data-kbc-review-file={rowAttr !== "map" ? file.path : undefined}
        >
          {/* The row takes a click anywhere; what the keyboard and a screen reader use is the button in it.
              The checkbox and the badge beside it could not be reached inside one big button. */}
          <div
            ref={current ? currentRef : undefined}
            className={
              "kbc-ftree__row kbc-ftree__row--file" +
              (current ? " is-current" : "") +
              (treeCursor === id ? " is-cursor" : "") +
              (changed ? "" : " kbc-ftree__row--plain")
            }
            style={{ paddingInlineStart: 8 + depth * 12 }}
            title={title}
            onClick={() => onPick(file.path)}
            {...fileRowAttrs(file.path, current)}
            data-kbc-ftree-changed={changed ? "1" : "0"}
          >
            <button
              type="button"
              className="kbc-ftree__open"
              tabIndex={tabIndex}
              aria-current={current ? "true" : undefined}
              data-kbc-ftree-id={id}
            >
              <span className="kbc-ftree__twist" aria-hidden />
              <FileKindIcon lang={lang} />
              <span className="kbc-ftree__name kbc-ftree__path" data-kbc-ftree-path={file.path}>
                {shown}
              </span>
            </button>
            {/* V80-M1 — "changed files marked by their status chip and
                unchanged ones plain": an unchanged row (mode="all" only,
                `changed` false) shows neither the +/- stat span nor the
                viewed checkbox (its `blob_sha` is already "" for a
                synthetic row, which would hide the checkbox anyway — this
                also drops the always-"+0 −0" span that would otherwise
                read as a real, checked diff stat). */}
            {changed && (
              <span className="kbc-rmap__stats">
                <span className="kbc-review__file-add">+{file.additions}</span>{" "}
                <span className="kbc-review__file-del">−{file.deletions}</span>
              </span>
            )}
            {riskAvailable && changed && (
              <RiskBadge file={file} riskRow={riskByPath?.get(file.path)} tabIndex={tabIndex} />
            )}
            {onToggleViewed && changed && (
              <label className="kbc-review__file-viewed" onClick={(e) => e.stopPropagation()}>
                <input
                  type="checkbox"
                  tabIndex={tabIndex}
                  checked={!!(file.viewed && !file.viewed_stale)}
                  onChange={() => onToggleViewed(file)}
                  aria-label={file.viewed && !file.viewed_stale ? "mark unviewed" : "mark viewed"}
                  data-kbc-review-viewed={file.path}
                />
              </label>
            )}
            <span className="kbc-rmap__chips">
              {st?.viewed && (
                <Chip
                  cls={"kbc-rmap__chip--viewed" + (st.viewedStale ? " kbc-rmap__chip--stale" : "")}
                  label={st.viewedStale ? "viewed?" : "viewed"}
                  title={
                    st.viewedStale
                      ? "marked viewed, but this file's blob has changed since"
                      : "marked viewed at this blob"
                  }
                  attr={{ "data-kbc-rdiff-map-viewed": st.viewedStale ? "stale" : "1" }}
                />
              )}
              {(st?.openComments ?? 0) > 0 && (
                <Chip
                  cls="kbc-rmap__chip--comments"
                  label={
                    <>
                      <Icon.Comment aria-hidden="true" />
                      {st?.openComments}
                    </>
                  }
                  title={`Open comment threads: ${st?.openComments}`}
                  attr={{ "data-kbc-rdiff-map-comments": String(st?.openComments) }}
                />
              )}
              {(st?.findings ?? 0) > 0 && (
                <Chip
                  cls="kbc-rmap__chip--findings"
                  label={
                    <>
                      <Icon.Warn aria-hidden="true" />
                      {st?.findings}
                    </>
                  }
                  title={`Findings in this file: ${st?.findings}`}
                  attr={{ "data-kbc-rdiff-map-findings": String(st?.findings) }}
                />
              )}
              {(st?.drafts ?? 0) > 0 && (
                <Chip
                  cls="kbc-rmap__chip--draft"
                  label={`${st?.drafts} draft`}
                  title={`Unpublished drafts on this file: ${st?.drafts}`}
                  attr={{ "data-kbc-rdiff-map-drafts": String(st?.drafts) }}
                />
              )}
              {(st?.noise ?? []).map((n) => (
                <Chip
                  key={n}
                  cls={`kbc-rmap__chip--noise kbc-noise--${n}`}
                  label={n}
                  title={`Probably noise: ${n}. The hunk says why`}
                  attr={{ "data-kbc-rdiff-map-noise": n }}
                />
              ))}
            </span>
          </div>
          {expandedPath === file.path && expandedContent}
        </div>
      </li>
    );
  }

  function renderNode(node: StatusSection["tree"][number], depth: number, status: FileStatusKind) {
    if (node.kind === "folder") return renderFolder(node, depth, status);
    return renderFile(node.file, node.name, depth, status);
  }

  // V80-M1 — the "All files" tree has no status sections at all: one flat
  // walk, `renderFolder` reused verbatim (its `status` param is a filler —
  // see `visible`'s own comment above), `renderFile`'s new `changed`
  // argument telling it whether THIS path is a real `files_changed` row.
  function renderNodeAll(node: FileTreeNode, depth: number) {
    if (node.kind === "folder") return renderFolder(node, depth, "modified");
    return renderFile(node.file, node.name, depth, "modified", changedPaths?.has(node.file.path) ?? true);
  }

  if (mode !== "all" && files.length === 0) {
    return <p className="kbc-rmap__note">No files in this patchset.</p>;
  }

  return (
    <div
      ref={rootRef}
      className="kbc-ftree"
      role="group"
      onKeyDown={onTreeKey}
      data-kbc-ftree
      data-kbc-ftree-mode={mode}
      aria-label={mode === "all" ? "All files" : "Review files"}
    >
      {mode === "all" ? (
        allTree && allTree.length > 0 ? (
          <ul className="kbc-ftree__list">{allTree.map((n) => renderNodeAll(n, 0))}</ul>
        ) : (
          <div data-kbc-ftree-all-loading>
            <LoadingRows rows={8} rowHeight="24px" label="Loading all files" />
          </div>
        )
      ) : (
        sections.map((sec) => {
          const closed = collapsedSections.has(sec.status);
          return (
            <section
              key={sec.status}
              className="kbc-ftree__section"
              data-kbc-rdiff-map-status={sec.status}
              data-kbc-rdiff-map-chapter={sec.label}
            >
              <button
                type="button"
                className="kbc-ftree__section-head"
                aria-expanded={!closed}
                onClick={() => toggleSection(sec.status)}
                data-kbc-ftree-section={sec.status}
              >
                <span className="kbc-ftree__twist" aria-hidden>
                  {closed ? <Icon.Chevron /> : <Icon.ChevDown />}
                </span>
                <h2 className="kbc-rmap__chapter-head">
                  {sec.label}
                  <span className="kbc-rmap__chapter-n">{countsText(sec.counts)}</span>
                </h2>
              </button>
              {!closed && <ul className="kbc-ftree__list">{sec.tree.map((n) => renderNode(n, 0, sec.status))}</ul>}
            </section>
          );
        })
      )}
    </div>
  );
}
