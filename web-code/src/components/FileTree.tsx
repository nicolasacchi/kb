import { createPortal } from "react-dom";
import {
  forwardRef,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useId,
  useImperativeHandle,
  useMemo,
  useRef,
  useState,
} from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Icon } from "./iconSet";
import { fetchTree, fetchTreeV2 } from "../api/client";
import { rungForMouse, type RampRung } from "../nav/ramp";
import type {
  EntryKind,
  HotspotRow,
  TreeEntry,
  TreeLane,
  TreeRow,
  TreeV2Response,
  TreeView,
} from "../api/types";
import { useHotspotsMap } from "../hooks/useBehavioral";
import { ancestorDirs, buildTreeRows, legacyRowsToTreeRows, toggleExpanded } from "../lib/tree";
import { fromWire, highlightSegments } from "../lib/matchRanges";
import {
  dirKey,
  expandParam,
  nextRowWith,
  routeFilterBox,
  selectionCli,
  stickyAncestors,
  treeCli,
  SELECTION_ACTIONS,
  type TreeMode,
} from "../lib/treeQuery";
import { attentionTintStyle } from "../lib/attentionRamp";
import { loadAttentionOverlay, saveAttentionOverlay, savePresenceOverlay } from "../lib/prefs";
import { rowPresence } from "../lib/presenceRow";
import { usePresenceView } from "../hooks/usePresence";
import { markOpened, setCurrentFile } from "../lib/presenceStore";
import { PresenceGlyph } from "./PresenceGlyph";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { rovingIndex } from "@kb/ui/rowKeys";
import { useIsMobile } from "../hooks/useIsMobile";

export interface FileTreeHandle {
  /// `/` — jump focus into the quick-filter input.
  focusFilter: () => void;
  /// j/k — move the row cursor by `delta` rows.
  moveFocus: (delta: number) => void;
  /// Enter — open the focused row (expand a dir/group, select a file) into
  /// whichever pane the caller currently considers focused. Shift+Enter
  /// (Wave E) — open a FILE row specifically into pane2 regardless of which
  /// pane is focused; a no-op distinction for a directory row (still just
  /// expands/collapses either way).
  activateFocused: (target?: "focused" | "pane2") => void;
  /// V70-H1 — `Ctrl-w h`'s "return to the tree" gesture. A bare
  /// `document.activeElement?.blur()` with nothing else explicitly focused
  /// leaves `document.activeElement` reporting `<body>` as the spec's
  /// FALLBACK query result, but fires no `focus`/`focusin` EVENT anywhere
  /// (per the DOM spec — `<body>` isn't natively focusable) — so
  /// `Reader.tsx`'s `focusin` listener (the only thing that flips
  /// `bufferFocused`, which is what actually gates `CommandRoot`'s scope
  /// to `"tree"`) never fires, and every tree-scope key silently no-ops
  /// forever, for a real user in a real browser, not just under test.
  /// `focusContainer` fires a REAL, event-generating focus transfer so
  /// that listener runs — see the implementation's own doc for why a
  /// natively-focusable element is used rather than a `tabIndex=-1` div
  /// (empirically unreliable here: a plain div's `.focus()` did not
  /// always dispatch a `focus`/`focusin` event, even fully visible and
  /// correctly `tabIndex`ed, while a real `<input>`'s always did).
  focusContainer: () => void;
  /// V70-A6 — the focused row's path + kind, for the Ramp's keyboard rungs
  /// (`o`/`O`/`Ctrl-Enter`), which open a row ELSEWHERE rather than
  /// activating it here. `null` when the focused row is a directory or the
  /// tree is empty: only a file has somewhere else to be opened.
  focusedFile: () => { path: string; kind: EntryKind } | null;

  // ── V71-F1 additions ────────────────────────────────────────────────
  /// `t`/`T` — cycle the PROJECTION (physical → role → namespace →
  /// change). The vocabulary comes from the daemon's own
  /// `views_available`, never a list hardcoded here.
  cycleView: (delta: number) => void;
  /// `Ctrl-Alt-f` — flip the filter box between VS Code's two modes.
  toggleFilterMode: () => void;
  /// `d` — cycle the decoration-lane preset (reading / reviewing /
  /// archaeology). Three lanes is a budget, not a starting point.
  cycleLanes: () => void;
  /// `Space` — toggle the focused row into the selection.
  toggleSelect: () => void;
  /// `a` — open the selection's action menu (every action prints its CLI).
  openActions: () => void;
  /// `]c`/`[c` and `]a`/`[a` — walk to the next row carrying a change or
  /// an open annotation. Returns `false` when there is none, so the caller
  /// can say so instead of silently doing nothing.
  jump: (lane: "change" | "annot", dir: 1 | -1) => boolean;
  /// `g R` — reveal a path in the tree from anywhere in the app: expand
  /// its ancestors and focus its row.
  reveal: (path: string) => void;
}

export interface FileTreeProps {
  repo: string;
  /// Named `gitRef`, not `ref` — `ref` is React's own reserved forwarding
  /// prop (this component already takes one, for `FileTreeHandle`).
  gitRef?: string;
  selectedPath: string;
  /// Wave E — `target` is `"pane2"` for a Shift+Enter/Shift+click open,
  /// otherwise `undefined` (open into whichever pane `Reader.tsx` currently
  /// considers focused — the pre-Wave-E default). Directory rows ignore it
  /// (expand/collapse has no pane).
  onSelect: (path: string, kind: EntryKind, target?: "focused" | "pane2") => void;
  /// V70-A6 — the Ramp (§P7). A tree row was a `<div onClick>` with no href,
  /// so Cmd-click and middle-click silently did NOTHING (the recon's table of
  /// six such surfaces). They now route through the one shared handler.
  /// Absent ⇒ pre-A6 behaviour exactly.
  onRamp?: (rung: RampRung, path: string, kind: EntryKind) => void;
  /// V72-G1.2 — a scope the SHELL imposes, not one the operator typed. The
  /// dossier center passes `ns:<Fqn>` here so the tree narrows to the entity's
  /// files and its namespace children.
  ///
  /// This is deliberately the EXISTING kbc-scope/1 mechanism (`?scope=`, the
  /// `ns` atom `SCOPE_ATOM_SPECS` already declares over the V71-G0 entity
  /// index) rather than a second tree or a second projection: one tree, one
  /// wire, one honesty strip. When the operator ALSO types something, the two
  /// compose rather than one silently winning — a fuzzy box rides along as
  /// `?filter=`, and a typed SCOPE is `&&`-joined with this one, which is
  /// kbc-scope/1's own composition rather than a precedence rule invented
  /// here.
  derivedScope?: { scope: string; label: string; onClear: () => void } | null;
}

const ROW_HEIGHT = 24;
/// PH2-CREAD-B: a phone row is a real 44 px touch target. The virtualizer stride (`estimateSize`) and the
/// painted height are the same number, so rows never overlap (they were 24 px apart and 40 px tall).
const ROW_HEIGHT_PHONE = 44;

export function treeRowHeight(isMobile: boolean): number {
  return isMobile ? ROW_HEIGHT_PHONE : ROW_HEIGHT;
}

/// Rows one request asks for. Well under the daemon's own
/// `MAX_TREE_ROWS`; the daemon reports `truncated` either way and this
/// component renders that verbatim rather than hiding it.
const ROW_LIMIT = 2000;

/// Worktrees named one by one before the rest becomes a count.
const WORKTREE_LINES = 2;

/// `d` cycles these. Three lanes is the daemon's hard budget; the DEFAULT
/// is one cheap lane (`annot` is a single grouped sqlite read), because
/// `git` costs a `git diff` subprocess per request and nobody should pay
/// for it until they ask.
const LANE_PRESETS: { id: string; lanes: TreeLane[]; title: string }[] = [
  { id: "reading", lanes: ["annot"], title: "reading — open questions only" },
  { id: "reviewing", lanes: ["git", "review", "findings"], title: "reviewing — change · viewed · findings" },
  { id: "archaeology", lanes: ["git", "annot", "todo"], title: "archaeology — change · questions · TODOs" },
  { id: "off", lanes: [], title: "off — no decorations" },
];

function LabelWithHighlight({ row }: { row: TreeRow }) {
  const ranges = fromWire(row.match_ranges);
  if (ranges.length === 0) return <>{row.label}</>;
  return (
    <>
      {highlightSegments(row.label, ranges).map((seg, i) =>
        seg.hit ? (
          <mark key={i} className="kbc-speedsearch__mark">
            {seg.text}
          </mark>
        ) : (
          <span key={i}>{seg.text}</span>
        ),
      )}
    </>
  );
}

/// The three decoration slots, rendered from the daemon's `facts`. A lane
/// that was not requested is ABSENT from `facts` and renders nothing; a
/// lane that WAS requested and found nothing renders nothing either, which
/// is why the header names the active preset — the row cannot say "I asked
/// and the answer was zero" in one character.
function FactsCells({ facts }: { facts: TreeRow["facts"] }) {
  if (!facts) return null;
  const cells: { key: string; text: string; title: string; cls: string }[] = [];
  if (facts.git) {
    cells.push({ key: "git", text: facts.git, title: `git: ${facts.git} vs the base`, cls: "git" });
  } else if (facts.git_changed) {
    cells.push({
      key: "git",
      text: String(facts.git_changed),
      title: `${facts.git_changed} changed file(s) in this subtree`,
      cls: "git",
    });
  }
  if (facts.review) {
    cells.push({ key: "rv", text: facts.review === "viewed" ? "✓" : "○", title: `review: ${facts.review}`, cls: "review" });
  } else if (facts.review_total) {
    cells.push({
      key: "rv",
      text: `${facts.review_viewed ?? 0}/${facts.review_total}`,
      title: "review: viewed / in this review",
      cls: "review",
    });
  }
  if (facts.findings) {
    cells.push({
      key: "fd",
      text: facts.findings === "blocker" ? "▲" : "▪",
      title: `worst finding here: ${facts.findings}`,
      cls: `findings findings--${facts.findings}`,
    });
  }
  if (facts.annot) {
    cells.push({ key: "an", text: String(facts.annot), title: `${facts.annot} open annotation(s)`, cls: "annot" });
  }
  if (facts.todo) {
    cells.push({ key: "td", text: String(facts.todo), title: `${facts.todo} TODO/FIXME`, cls: "todo" });
  }
  if (facts.bookmark) {
    cells.push({ key: "bm", text: "⚑", title: `${facts.bookmark} bookmark(s)`, cls: "bookmark" });
  }
  if (cells.length === 0) return null;
  return (
    <span className="kbc-tree__lanes" aria-hidden>
      {cells.map((c) => (
        <span key={c.key} className={`kbc-tree__lane kbc-tree__lane--${c.cls}`} title={c.title}>
          {c.text}
        </span>
      ))}
    </span>
  );
}

function hotspotTitle(row: HotspotRow): string {
  const t = row.hotspot.terms;
  const parts = [
    `score ${row.hotspot.score.toFixed(2)}`,
    `churn_rank ${t.churn_rank}`,
    `complexity_rank ${t.complexity_rank}`,
  ];
  if (t.pain != null) parts.push(`pain ${t.pain.toFixed(2)}`);
  return parts.join(" · ");
}

/// Left rail: the PROJECTED tree (`GET /api/tree/2`, kbc-tree/1). The
/// projection, its decoration aggregates and its match ranges are all
/// computed ONCE server-side — this component renders rows it did not
/// compute and never re-derives a count from them (the evidence report's
/// "two renderers of one projection will diverge" risk).
///
/// One exception, stated rather than hidden: kbc-tree/1 projects the mirror
/// INDEX, so while the reader is browsing a non-default ref the dock keeps
/// the pre-existing per-directory `GET /api/tree` listing, adapted into the
/// same row shape by `lib/tree.ts`'s `legacyRowsToTreeRows`. Only the data
/// SOURCE branches; the render, the keyboard model and the handle are one.
/// Tree-as-of-a-ref proper is F18 and is deferred.
const FileTree = forwardRef<FileTreeHandle, FileTreeProps>(function FileTree(
  { repo, gitRef, selectedPath, onSelect, onRamp, derivedScope = null },
  handleRef,
) {
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set(ancestorDirs(selectedPath)));
  const [openGroups, setOpenGroups] = useState<Set<string>>(() => new Set());
  const [box, setBox] = useState("");
  const [mode, setMode] = useState<TreeMode>("filter");
  const [view, setView] = useState<TreeView>("physical");
  const [lanePreset, setLanePreset] = useState(0);
  const [focusedIndex, setFocusedIndex] = useState(0);
  const [selected, setSelected] = useState<Set<string>>(() => new Set());
  const [actionsOpen, setActionsOpen] = useState(false);
  const [firstVisible, setFirstVisible] = useState(0);
  // V3.2-B3 — attention overlay default OFF, pref-persisted.
  const [attentionOn, setAttentionOn] = useState(() => loadAttentionOverlay());
  const filterInputRef = useRef<HTMLInputElement | null>(null);
  const scrollParentRef = useRef<HTMLDivElement | null>(null);
  const focusedRowId = useId();
  /// A file whose row should take the cursor as soon as the tree has it: its
  /// folders may still be loading. Any move of the operator's own drops it.
  const wantRef = useRef<string | null>(null);

  const hotspotsMap = useHotspotsMap(repo, attentionOn);
  // OL PRES3 - rows the live mirror named, attributed by kb's presence relay.
  const presence = usePresenceView(repo);
  const isMobile = useIsMobile();
  const rowH = treeRowHeight(isMobile);
  const [optionsOpen, setOptionsOpen] = useState(false);

  // Opening a file clears its presence mark (the seen-set): only a touch
  // AFTER this instant lights the row again.
  useEffect(() => {
    if (!repo) return undefined;
    // Remember what is open, so a touch that lands on it later counts as seen.
    setCurrentFile(repo, selectedPath || undefined);
    if (selectedPath) markOpened(repo, selectedPath);
    return () => setCurrentFile(repo, undefined);
  }, [repo, selectedPath]);
  const lanes = LANE_PRESETS[lanePreset % LANE_PRESETS.length];

  // kbc-tree/1 is index-only — see the component doc.
  const atRef = !!gitRef && gitRef !== "HEAD";

  // Re-expand the new selection's ancestors when the selected path changes
  // out from under us (e.g. a breadcrumb click, or a search-result jump)
  // and isn't already visible.
  useEffect(() => {
    setExpanded((prev) => {
      const need = ancestorDirs(selectedPath);
      if (need.every((d) => prev.has(d))) return prev;
      const next = new Set(prev);
      for (const d of need) next.add(d);
      return next;
    });
    wantRef.current = selectedPath || null;
  }, [selectedPath]);

  const routed = useMemo(() => {
    const boxed = routeFilterBox(box);
    if (!derivedScope) return boxed;
    // A typed SCOPE is `&&`-joined (kbc-scope/1's own composition, so the
    // daemon still parses ONE expression and still refuses the whole thing
    // honestly if either half is bad); a typed FILTER rides alongside as
    // `?filter=`, narrowing WITHIN the scope. Neither silently replaces the
    // scope the shell imposed, and the chip below says the scope is on.
    const scope = boxed.scope
      ? `(${derivedScope.scope}) && (${boxed.scope})`
      : derivedScope.scope;
    return { ...boxed, scope };
  }, [box, derivedScope]);
  const expandCsv = useMemo(
    () => expandParam([...Array.from(expanded).map(dirKey), ...Array.from(openGroups)]),
    [expanded, openGroups],
  );

  const treeKey = [
    "tree2",
    repo,
    view,
    expandCsv,
    routed.scope ?? "",
    routed.filter ?? "",
    mode,
    lanes.id,
  ];
  const projected = useQuery({
    queryKey: treeKey,
    // Opening a folder or changing the marks asks for the same list again with
    // more on it, so the rows stay until the answer is there: an empty tree in
    // between lost the scroll position and the cursor. Another repo, view or
    // filter is another list, and its rows must not be opened by mistake.
    placeholderData: (previous, previousQuery) =>
      previousQuery && [1, 2, 4, 5, 6].every((i) => previousQuery.queryKey[i] === treeKey[i])
        ? previous
        : undefined,
    queryFn: () =>
      fetchTreeV2({
        repo,
        view,
        depth: 1,
        expand: expandCsv || undefined,
        scope: routed.scope,
        filter: routed.filter,
        mode,
        decorate: lanes.lanes.length > 0 ? lanes.lanes.join(",") : undefined,
        limit: ROW_LIMIT,
      }),
    enabled: repo !== "" && !atRef,
  });

  // --- the ref-browsing fallback (see the component doc) ----------------
  const dirsToLoad = useMemo(() => ["", ...Array.from(expanded)], [expanded]);
  const dirQueries = useQueries({
    queries: dirsToLoad.map((dir) => ({
      queryKey: ["tree", repo, dir, gitRef ?? null],
      queryFn: () => fetchTree(repo, dir, gitRef),
      enabled: repo !== "" && atRef,
    })),
  });
  const entriesByPath = new Map<string, TreeEntry[]>();
  dirsToLoad.forEach((dir, i) => {
    const data = dirQueries[i]?.data;
    if (data) entriesByPath.set(dir, data.entries);
  });

  const response: TreeV2Response | undefined = atRef ? undefined : projected.data;
  const rows: TreeRow[] = useMemo(() => {
    if (atRef) return legacyRowsToTreeRows(buildTreeRows(entriesByPath, expanded), expanded);
    return response?.rows ?? [];
    // `entriesByPath` is rebuilt every render (a variable-length
    // `useQueries` set has no stable memo boundary — the pre-V71-F1 code
    // said so and this keeps the same trade), so the legacy branch keys on
    // the two things that actually change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [atRef, response, expanded, dirQueries.map((q) => q.dataUpdatedAt).join(",")]);

  useEffect(() => {
    setFocusedIndex((i) => Math.max(0, Math.min(i, rows.length - 1)));
  }, [rows.length]);

  // The open file's row takes the cursor (and so scrolls into view), once per
  // file: a deep link used to open the tree at its top, far from the file.
  useEffect(() => {
    const want = wantRef.current;
    if (want === null) return;
    const i = rows.findIndex((r) => r.kind === "file" && r.path === want);
    if (i < 0) return;
    wantRef.current = null;
    setFocusedIndex(i);
  }, [rows, selectedPath]);

  const moveCursor = useCallback((next: (i: number) => number) => {
    wantRef.current = null;
    setFocusedIndex(next);
  }, []);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollParentRef.current,
    estimateSize: () => rowH,
    overscan: 12,
  });
  // The stride follows the viewport class (a rotation / resize across 860 px): drop cached sizes.
  useEffect(() => {
    virtualizer.measure();
  }, [rowH, virtualizer]);

  const virtualItems = virtualizer.getVirtualItems();
  useEffect(() => {
    const top = virtualItems[0]?.index ?? 0;
    setFirstVisible(top);
  }, [virtualItems]);

  const sticky = useMemo(() => stickyAncestors(rows, firstVisible), [rows, firstVisible]);

  const activate = useCallback(
    (row: TreeRow, target?: "focused" | "pane2") => {
      if (row.kind === "file") {
        if (row.path) onSelect(row.path, "file", target);
        return;
      }
      if (row.kind === "dir" && row.path) {
        setExpanded((prev) => toggleExpanded(prev, row.path as string));
        return;
      }
      // A `group`/`entity` row is not a directory — its open-state key is
      // the daemon's own row id, never a path this component invents.
      setOpenGroups((prev) => {
        const next = new Set(prev);
        if (next.has(row.id)) next.delete(row.id);
        else next.add(row.id);
        return next;
      });
    },
    [onSelect],
  );

  const revealPath = useCallback(
    (path: string) => {
      setExpanded((prev) => {
        const next = new Set(prev);
        for (const d of ancestorDirs(path)) next.add(d);
        return next;
      });
      const i = rows.findIndex((r) => r.kind === "file" && r.path === path);
      if (i >= 0) setFocusedIndex(i);
      wantRef.current = i >= 0 ? null : path;
    },
    [rows],
  );

  useImperativeHandle(
    handleRef,
    () => ({
      focusFilter: () => filterInputRef.current?.focus(),
      moveFocus: (delta: number) => {
        moveCursor((i) => Math.max(0, Math.min(i + delta, rows.length - 1)));
      },
      activateFocused: (target) => {
        const row = rows[focusedIndex];
        if (row) activate(row, target);
      },
      // V70-H1 — a real `<input>`'s `.focus()` reliably dispatches a
      // `focus`/`focusin` event (unlike a `tabIndex=-1` div's, empirically
      // — see the interface doc); hand it on to the list so the operator
      // isn't left with a cursor in the filter box. Polls for REAL
      // visibility (`offsetParent`) rather than trusting a fixed number
      // of frames: this tree is always MOUNTED regardless of the dock's
      // collapsed state (`Desk.tsx` renders `{dock}` unconditionally
      // inside the `<aside>`, only the PANEL's size changes), and the
      // panel's actual resize is a SEPARATE, LATER `useEffect` there.
      focusContainer: () => {
        let attempts = 0;
        const tryFocus = () => {
          attempts += 1;
          const el = filterInputRef.current;
          if (el && el.offsetParent !== null) {
            el.focus();
            el.blur();
            scrollParentRef.current?.focus({ preventScroll: true });
            return;
          }
          if (attempts < 25) window.setTimeout(tryFocus, 20);
        };
        tryFocus();
      },
      focusedFile: () => {
        const row = rows[focusedIndex];
        return row && row.kind === "file" && row.path
          ? { path: row.path, kind: "file" as EntryKind }
          : null;
      },
      cycleView: (delta: number) => {
        const available = response?.views_available ?? ["physical"];
        const at = Math.max(0, available.indexOf(view));
        const next = available[(at + delta + available.length) % available.length];
        setView(next);
        setFocusedIndex(0);
      },
      toggleFilterMode: () => setMode((m) => (m === "filter" ? "highlight" : "filter")),
      cycleLanes: () => setLanePreset((p) => (p + 1) % LANE_PRESETS.length),
      toggleSelect: () => {
        const row = rows[focusedIndex];
        if (!row || row.kind !== "file" || !row.path) return;
        setSelected((prev) => {
          const next = new Set(prev);
          if (next.has(row.path as string)) next.delete(row.path as string);
          else next.add(row.path as string);
          return next;
        });
      },
      openActions: () => setActionsOpen(true),
      jump: (lane, dir) => {
        const i = nextRowWith(rows, focusedIndex, dir, lane);
        if (i < 0) return false;
        moveCursor(() => i);
        return true;
      },
      reveal: revealPath,
    }),
    [rows, focusedIndex, activate, response, view, revealPath, moveCursor],
  );

  /// The list's own keys while it has focus. Every key used is prevented, so
  /// the app's key layer, which has the same arrows in one key style, does not
  /// step a second time. Enter and Space stay with that layer.
  function onTreeKeyDown(e: ReactKeyboardEvent<HTMLDivElement>) {
    if (e.target !== e.currentTarget || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    const row = rows[focusedIndex];
    if (!row) return;
    const isDir = row.kind !== "file";
    const open = isDir && (row.kind === "dir" && row.path ? expanded.has(row.path) : openGroups.has(row.id));
    switch (e.key) {
      case "ArrowDown":
      case "ArrowUp":
      case "Home":
      case "End": {
        const next = rovingIndex(e.key, focusedIndex, rows.length);
        if (next !== null) moveCursor(() => next);
        break;
      }
      case "ArrowRight":
        if (isDir && !open) activate(row);
        else if (isDir && (rows[focusedIndex + 1]?.depth ?? -1) > row.depth) moveCursor((i) => i + 1);
        break;
      case "ArrowLeft":
        if (open) {
          activate(row);
        } else {
          for (let i = focusedIndex - 1; i >= 0; i--) {
            if (rows[i].depth < row.depth) {
              moveCursor(() => i);
              break;
            }
          }
        }
        break;
      default:
        return;
    }
    e.preventDefault();
  }

  useEffect(() => {
    virtualizer.scrollToIndex(focusedIndex, { align: "auto" });
  }, [focusedIndex, virtualizer]);

  const selectedPaths = useMemo(() => Array.from(selected).sort(), [selected]);
  const cliLine = treeCli({
    repo,
    view,
    scope: response?.scope_applied ? response?.scope ?? undefined : undefined,
    filter: routed.filter,
    mode,
    decorate: lanes.lanes,
  });

  const filterInput = (
    <input
      ref={filterInputRef}
      className="kbc-tree__filter"
      type="text"
      placeholder={mode === "filter" ? "Filter files…" : "Highlight files…"}
      aria-label="Filter files"
      value={box}
      onChange={(e) => {
        setBox(e.target.value);
        // Enter opens the row the cursor is on: with a new filter that is the
        // first match. An emptied box goes back to the open file.
        moveCursor(() => 0);
        if (e.target.value === "") wantRef.current = selectedPath || null;
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          setBox("");
          if (box !== "") wantRef.current = selectedPath || null;
          (e.target as HTMLInputElement).blur();
          return;
        }
        if (e.key === "f" && e.ctrlKey && e.altKey) {
          e.preventDefault();
          setMode((m) => (m === "filter" ? "highlight" : "filter"));
          return;
        }
        if (e.key === "Enter") {
          e.preventDefault();
          const row = rows[focusedIndex] ?? rows[0];
          if (row) activate(row, e.shiftKey ? "pane2" : undefined);
          return;
        }
        if (e.key === "ArrowDown") {
          e.preventDefault();
          moveCursor((i) => Math.max(0, Math.min(i + 1, rows.length - 1)));
          return;
        }
        if (e.key === "ArrowUp") {
          e.preventDefault();
          moveCursor((i) => Math.max(0, i - 1));
        }
      }}
    />
  );

  const optionsRows: MoreRow[] = [
    { kind: "heading", label: "View" },
    ...(response?.views_available ?? ["physical"]).map(
      (v): MoreRow => ({
        label: v,
        pressed: v === view,
        keepOpen: true,
        attrs: { "data-kbc-tree-view-btn": v },
        onSelect: () => {
          setView(v);
          setFocusedIndex(0);
        },
      }),
    ),
    { kind: "heading", label: "Overlays" },
    {
      kind: "switch",
      label: "Attention overlay",
      caption: "Tint files by hotspot attention score",
      checked: attentionOn,
      attrs: { "data-kbc-attention-toggle": "" },
      onToggle: (on) => {
        setAttentionOn(on);
        saveAttentionOverlay(on);
      },
    },
    {
      label: "Presence",
      caption: presence.caption ? `unavailable: ${presence.caption}` : "Mark files agents just changed",
      pressed: presence.pref,
      keepOpen: true,
      attrs: {
        "data-kbc-presence-toggle": "",
        ...(presence.caption ? { "data-kbc-presence-caption": presence.caption } : {}),
      },
      onSelect: () => savePresenceOverlay(!presence.pref),
    },
    { kind: "heading", label: "Filter" },
    {
      // Labels stay fixed: MoreSheet keys rows by label, and a changed key would remount the focused button.
      label: "Filter mode",
      caption: `${mode} - highlight keeps every row, filter prunes non-matches`,
      keepOpen: true,
      attrs: { "data-kbc-tree-mode-btn": "" },
      onSelect: () => setMode((m) => (m === "filter" ? "highlight" : "filter")),
    },
    {
      label: "Decorations",
      caption: `${lanes.id} - ${lanes.title}`,
      keepOpen: true,
      attrs: { "data-kbc-tree-lanes": lanes.id },
      onSelect: () => setLanePreset((p) => (p + 1) % LANE_PRESETS.length),
    },
  ];

  return (
    <div
      className={"kbc-tree" + (presence.reduced ? " kbc-tree--reduced-motion" : "")}
      data-kbc-tree
      data-kbc-tree-view={view}
      data-kbc-tree-mode={mode}
      data-kbc-attention-overlay={attentionOn ? "on" : "off"}
      data-kbc-presence-overlay={presence.pref ? "on" : "off"}
    >
      {isMobile ? (
        <div className="kbc-tree__head">
          {filterInput}
          <button
            type="button"
            className="kbc-tree__options"
            aria-label="Tree options"
            aria-haspopup="dialog"
            data-kbc-tree-options
            onClick={() => setOptionsOpen(true)}
          >
            <Icon.More aria-hidden />
          </button>
        </div>
      ) : (
      <div className="kbc-tree__head">
        <div className="kbc-tree__views" role="group" aria-label="Tree projection">
          {(response?.views_available ?? ["physical"]).map((v) => (
            <button
              key={v}
              type="button"
              className={"kbc-tree__view" + (v === view ? " is-active" : "")}
              data-kbc-tree-view-btn={v}
              aria-pressed={v === view}
              onClick={() => {
                setView(v);
                setFocusedIndex(0);
              }}
            >
              {v}
            </button>
          ))}
        </div>
      </div>
      )}
      {isMobile ? null : filterInput}
      <div className="kbc-tree__filter-meta">
        {isMobile ? null : (
        <>
        <button
          type="button"
          className="kbc-tree__mode"
          data-kbc-tree-mode-btn
          aria-label={`filter mode: ${mode}`}
          title="Ctrl-Alt-f — highlight keeps every row and badges the ancestors; filter prunes non-matches but keeps a match's ancestry"
          onClick={() => setMode((m) => (m === "filter" ? "highlight" : "filter"))}
        >
          {mode}
        </button>
        <button
          type="button"
          className="kbc-tree__lanes-btn"
          data-kbc-tree-lanes={lanes.id}
          title={`decorations: ${lanes.title} (press d to cycle)`}
          onClick={() => setLanePreset((p) => (p + 1) % LANE_PRESETS.length)}
        >
          {lanes.id}
        </button>
        <label className="kbc-tree__overlay-toggle" title="Tint files by hotspot attention score (history-derived, not quality)">
          <input
            type="checkbox"
            checked={attentionOn}
            onChange={(e) => {
              const on = e.target.checked;
              setAttentionOn(on);
              saveAttentionOverlay(on);
            }}
            data-kbc-attention-toggle
          />
          <span>attention</span>
        </label>
        <button
          type="button"
          className="kbc-tree__presence-toggle"
          aria-pressed={presence.pref}
          data-kbc-presence-toggle
          data-kbc-presence-caption={presence.caption}
          title={
            presence.caption
              ? `Mark files agents just changed (presence unavailable: ${presence.caption})`
              : "Mark files agents just changed, attributed by kb when it can"
          }
          onClick={() => savePresenceOverlay(!presence.pref)}
        >
          <Icon.Spark aria-hidden />
          <span>presence</span>
        </button>
        </>
        )}
        {response?.counts.matched !== undefined && response?.counts.matched !== null ? (
          <span className="kbc-tree__count">{response.counts.matched} matched</span>
        ) : null}
        {/* V72-G1.2 — the shell-imposed scope, stated with a way out. The
            honesty strip below already renders the REFUSAL case
            (`scope_applied: false`); a scope that IS in force was previously
            invisible, which is the same "a projection that hides work" failure
            from the other direction. */}
        {derivedScope ? (
          <span className="kbc-tree__scope-chip" data-kbc-tree-scope-chip={derivedScope.label}>
            scoped to {derivedScope.label}
            <button
              type="button"
              className="kbc-tree__scope-clear"
              onClick={derivedScope.onClear}
              data-kbc-tree-scope-clear
              title="leave the dossier and show the whole tree"
              aria-label={`clear the scope on ${derivedScope.label}`}
            >
              <Icon.X />
            </button>
          </span>
        ) : null}
      </div>

      {/* Honesty strip — every degrade, cap and refusal the daemon
          reported, rendered verbatim. Never summarised, never hidden. */}
      {atRef ? (
        <p className="kbc-tree__note" data-kbc-tree-note>
          browsing <code>{gitRef}</code> — showing the ref's own tree; projections and
          decorations are index-only (tree-as-of-a-ref is deferred)
        </p>
      ) : null}
      {response && response.scope_applied === false && response.scope ? (
        <p className="kbc-tree__note kbc-tree__note--warn" data-kbc-tree-note>
          scope not applied — showing the unscoped tree
        </p>
      ) : null}
      {(response?.notes ?? []).map((n) => (
        <p key={n} className="kbc-tree__note" data-kbc-tree-note>
          {n}
        </p>
      ))}
      {response?.truncated ? (
        <p className="kbc-tree__note kbc-tree__note--warn" data-kbc-tree-note>
          truncated: {response.truncated.returned} of {response.truncated.total ?? "?"} rows —{" "}
          {response.truncated.reason}
        </p>
      ) : null}

      {sticky.length > 0 ? (
        <div className="kbc-tree__sticky" data-kbc-tree-sticky aria-hidden>
          {sticky.map((r) => (
            <div
              key={r.id}
              className="kbc-tree__sticky-row"
              style={{ paddingLeft: `${8 + r.depth * 14}px`, height: rowH }}
            >
              <span className="kbc-tree__twisty" aria-hidden>
                <Icon.Chevron className="kbc-twisty is-open" />
              </span>
              {r.label}
            </div>
          ))}
        </div>
      ) : null}

      <div
        className="kbc-tree__scroll"
        ref={scrollParentRef}
        role="tree"
        aria-label="Files"
        tabIndex={0}
        aria-activedescendant={
          virtualItems.some((vi) => vi.index === focusedIndex) ? focusedRowId : undefined
        }
        onKeyDown={onTreeKeyDown}
      >
        <div role="presentation" style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {virtualItems.map((vi) => {
            const row = rows[vi.index];
            if (!row) return null;
            const isSelected = !!row.path && row.path === selectedPath;
            const isFocused = vi.index === focusedIndex;
            const isPicked = !!row.path && selected.has(row.path);
            const isOpen =
              row.kind === "dir" && row.path
                ? expanded.has(row.path)
                : openGroups.has(row.id);
            const hot =
              attentionOn && row.kind === "file" && row.path
                ? hotspotsMap.data?.get(row.path)
                : undefined;
            // Absence of a behavioral row ⇒ untinted (≠ zero score).
            const tint = attentionOn && hot ? attentionTintStyle(hot.hotspot.score) : undefined;
            // Presence: a file row shows its own mark; a COLLAPSED directory
            // its roll-up (lib/presenceRow.ts).
            const pr = rowPresence(
              row.kind === "file" && row.path ? presence.marks.get(row.path) : undefined,
              row.kind === "dir" && row.path ? presence.dirs.get(row.path) : undefined,
              isOpen,
            );
            return (
              <div
                key={row.id}
                role="treeitem"
                id={isFocused ? focusedRowId : undefined}
                aria-level={row.depth + 1}
                aria-selected={isSelected}
                aria-expanded={row.kind === "file" ? undefined : isOpen}
                className={
                  "kbc-tree__row" +
                  (isSelected ? " kbc-tree__row--selected" : "") +
                  (isFocused ? " kbc-tree__row--focused" : "") +
                  (isPicked ? " kbc-tree__row--picked" : "") +
                  (row.kind !== "file" ? " kbc-tree__row--dir" : "") +
                  (hot ? " kbc-tree__row--attention" : "") +
                  (pr ? ` ${pr.className}` : "")
                }
                style={{
                  position: "absolute",
                  top: 0,
                  left: 0,
                  width: "100%",
                  height: rowH,
                  transform: `translateY(${vi.start}px)`,
                  paddingLeft: `${8 + row.depth * 14}px`,
                  ...(tint ?? {}),
                  ...((pr?.style ?? {}) as CSSProperties),
                }}
                title={pr?.label ?? (hot ? hotspotTitle(hot) : row.path ?? undefined)}
                data-kbc-presence-level={pr ? String(pr.level) : undefined}
                data-kbc-presence-trust={pr?.trust}
                data-kbc-presence-sid={pr?.sid}
                data-kbc-presence-count={pr?.count !== undefined ? String(pr.count) : undefined}
                onMouseDown={(e) => {
                  const rung = rungForMouse(e);
                  if (!rung || rung === "here" || rung === "other" || row.kind !== "file" || !row.path || !onRamp)
                    return;
                  e.preventDefault();
                  moveCursor(() => vi.index);
                  onRamp(rung, row.path, "file");
                }}
                onClick={(e) => {
                  moveCursor(() => vi.index);
                  if ((e.ctrlKey || e.metaKey) && row.kind === "file" && row.path) {
                    const p = row.path;
                    setSelected((prev) => {
                      const next = new Set(prev);
                      if (next.has(p)) next.delete(p);
                      else next.add(p);
                      return next;
                    });
                    return;
                  }
                  activate(row, e.shiftKey ? "pane2" : undefined);
                }}
                data-kbc-kind={row.kind === "file" ? "file" : "dir"}
                data-kbc-row-kind={row.kind}
                data-kbc-attention-score={hot ? String(hot.hotspot.score) : undefined}
              >
                <span className="kbc-tree__twisty" aria-hidden>
                  {row.kind !== "file" ? (
                    <Icon.Chevron className={isOpen ? "kbc-twisty is-open" : "kbc-twisty"} />
                  ) : null}
                </span>
                <span className="kbc-tree__name">
                  <LabelWithHighlight row={row} />
                </span>
                {row.trust ? (
                  <span
                    className={`kbc-tree__trust kbc-tree__trust--${row.trust}`}
                    title={`this grouping is an inference: ${row.trust}`}
                  >
                    {row.trust}
                  </span>
                ) : null}
                {mode === "highlight" && row.kind !== "file" && (row.match_count ?? 0) > 0 ? (
                  <span className="kbc-tree__matchcount">{row.match_count}</span>
                ) : null}
                {pr ? <PresenceGlyph label={pr.label} count={pr.count} /> : null}
                <FactsCells facts={row.facts} />
              </div>
            );
          })}
        </div>
      </div>

      {response && response.unplaced_total > 0 ? (
        <details className="kbc-tree__unplaced" data-kbc-tree-unplaced>
          <summary>
            {response.unplaced_total} unplaced file(s) — the `{view}` projection could not place
            them
          </summary>
          {response.unplaced.map((r) => (
            <button
              key={r.id}
              type="button"
              className="kbc-tree__unplaced-row"
              onClick={() => r.path && onSelect(r.path, "file")}
            >
              {r.label}
            </button>
          ))}
        </details>
      ) : null}

      {selectedPaths.length > 0 ? (
        <div className="kbc-tree__selection" data-kbc-tree-selection>
          <span>{selectedPaths.length} selected</span>
          <button type="button" onClick={() => setActionsOpen((o) => !o)} data-kbc-tree-actions>
            Actions…
          </button>
          <button type="button" onClick={() => setSelected(new Set())}>
            Clear
          </button>
        </div>
      ) : null}

      {actionsOpen && selectedPaths.length > 0 ? (
        <div className="kbc-tree__actions" role="dialog" aria-label="Selection actions">
          {SELECTION_ACTIONS.map((a) => {
            const cli = selectionCli(a.id, { repo, paths: selectedPaths });
            return (
              <div key={a.id} className="kbc-tree__action">
                <div className="kbc-tree__action-label">
                  {a.label}
                  {a.exact ? null : <span className="kbc-tree__action-warn"> (template)</span>}
                </div>
                {a.note ? <div className="kbc-tree__action-note">{a.note}</div> : null}
                <code className="kbc-tree__action-cli">{cli}</code>
                <button
                  type="button"
                  onClick={() => void navigator.clipboard?.writeText(cli)}
                  title="copy the command"
                >
                  Copy CLI
                </button>
              </div>
            );
          })}
          <button type="button" onClick={() => setActionsOpen(false)}>
            Close
          </button>
        </div>
      ) : null}

      {/* What the presence lane has to say stands under the list: these lines
          come and go, and above it they pushed every row down. */}
      {presence.pref && presence.caption && presence.caption !== "kb disabled" ? (
        <p className="kbc-tree__note kbc-tree__note--muted" data-kbc-presence-note>
          presence unavailable: {presence.caption}
        </p>
      ) : null}
      {presence.pref && presence.burst && presence.burst.count > 0 ? (
        <p
          className="kbc-tree__note kbc-tree__note--muted"
          title="A checkout or a rebase, most likely"
          data-kbc-presence-burst
        >
          {presence.burst.count} files changed at once, not marked
        </p>
      ) : null}
      {presence.worktrees.slice(0, WORKTREE_LINES).map((w) => (
        <p
          key={w.worktree}
          className="kbc-tree__note kbc-tree__note--muted kbc-tree__note--line"
          title={`${w.files} file${w.files === 1 ? "" : "s"} edited in worktree ${w.worktree}, not in this checkout`}
          data-kbc-presence-worktree={w.worktree}
        >
          {w.files} file{w.files === 1 ? "" : "s"} edited in {w.worktree}
        </p>
      ))}
      {presence.worktrees.length > WORKTREE_LINES ? (
        <p
          className="kbc-tree__note kbc-tree__note--muted"
          title={presence.worktrees
            .slice(WORKTREE_LINES)
            .map((w) => `${w.worktree}: ${w.files}`)
            .join("\n")}
          data-kbc-presence-worktree-rest
        >
          and {presence.worktrees.length - WORKTREE_LINES} more worktree
          {presence.worktrees.length - WORKTREE_LINES === 1 ? "" : "s"}
        </p>
      ) : null}

      <details className="kbc-tree__cli" data-kbc-tree-cli>
        <summary>CLI</summary>
        <code>{cliLine}</code>
      </details>
      {isMobile && optionsOpen
        ? // Portalled out of the drawer: a transformed ancestor would make the sheet's fixed box relative to it.
          createPortal(
            <div data-kbc-tree-options-sheet>
              <MoreSheet open onClose={() => setOptionsOpen(false)} title="Tree options" rows={optionsRows} />
            </div>,
            document.body,
          )
        : null}
    </div>
  );
});

export default FileTree;
