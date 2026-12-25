// `ReviewDiff`'s CENTER renderers — one file's diff body, and the lazy
// section wrapper the all-files stream mounts per file (V73-K2b; moved out of
// `routes/ReviewDiff.tsx` verbatim, no behaviour change).
//
// The route shell owns the page-wide facts (the queries, the cursor, the
// noise index, the drafts); these two components own ONE file each and
// receive everything else as props — including the shared `DiffV2Api` bag,
// which is built once at the route level precisely so a per-file component
// never re-derives a page-wide number.
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import type { GithubThread, ReviewFileRow } from "../../api/types";
import DiffFile from "../../components/diff/DiffFile";
import FileHeaderLegend from "../../components/diff/FileHeaderLegend";
import { Icon } from "../../components/iconSet";
import { PhoneHeadMore, PhonePath } from "./phoneHead";
// S2-C — the shared Diagnostics inspector card (Reader mounts it via
// `InspectorRail`'s `diagnosticsCard` slot; here it's the diagnostics
// chip's on-demand expansion, `FileDiffBody`'s own doc).
import DiagnosticsCard from "../../components/provenance/DiagnosticsCard";
import type { HunkView } from "../../components/diff/HunkStrip";
import HunkTurnsPanel from "../../components/reviews/HunkTurnsPanel";
import { useDiagnostics } from "../../hooks/useDiagnostics";
import { useDiff } from "../../hooks/useDiff";
import { useFile } from "../../hooks/useFile";
import { useInViewOnce } from "../../hooks/useInViewOnce";
import { useReviewDiffComments } from "../../hooks/useReviewComments";
import { useDiffHighlights } from "../../hooks/useDiffHighlights";
import { useReviewImpact } from "../../hooks/useReviews";
import { buildDiagnosticsView, diagnosticGutterMarks, diagnosticsChipText } from "../../lib/diagnostics";
import { parseUnifiedDiff, type ParsedDiff } from "../../lib/diff";
import { githubThreadVisibleInOverlay, type OverlayMode } from "../../lib/diffFindings";
import { githubOrphansForPath, indexGithubThreadsByLine } from "../../lib/githubThreads";
import { impactChipText, topChangedSymbol } from "../../lib/reviewImpact";
import { codeUrl, type DiffCtxDial } from "../../lib/codeUrl";
import { shortSha } from "../../lib/format";
import { statusKind } from "../../lib/reviewFileTree";
import { stuckScrollDelta } from "../../lib/stickyHead";
import { estimateDiffRows } from "../../lib/diffRoom";
import { deepLinkExpands, hunkCollapse } from "../../lib/collapseOnTick";
import {
  hunkHasThreads,
  hunkId,
  hunkStats,
  hunkNewSpan,
  hunkOldSpan,
  hunkThreadCount,
  type HunkThreadRef,
} from "../../lib/diffHunks";
import {
  classifyHunk,
  noiseCollapses,
  type MovedIndex,
  type NoiseLabel,
  type NoiseMode,
} from "../../lib/diffNoise";
import {
  combineExpand,
  contextCaption,
  dialNeedsFile,
  emptyDiffView,
  expandHunk,
  fileLines,
  wholeFileHunk,
  type ExpandRequest,
} from "../../lib/diffContext";
import { draftsInSpan, type DraftsState } from "../../lib/reviewDrafts";
import type { DiffCommentsApi, DiffSide } from "../../lib/reviewComments";
import type { DiffMode } from "../../lib/prefs";
import { StateCard } from "@kb/ui/StateCard";

/// The space a diff will need, held open until it is here.
function DiffRoom({ rows }: { rows: number }) {
  return (
    <div
      className="kbc-rdiff__room"
      style={{ ["--rdiff-room-rows" as string]: String(rows) }}
      data-kbc-rdiff-room={rows}
    >
      <span className="kbc-rdiff__room-note">Loading the changes</span>
    </div>
  );
}

/// Rows to hold open for one file. Long lines wrap on a phone, so the same diff is taller there.
export function roomRows(
  file: Pick<ReviewFileRow, "status" | "additions" | "deletions">,
  ctx: DiffCtxDial | undefined,
  isMobile: boolean,
): number {
  const rows = estimateDiffRows(file, typeof ctx === "number" ? ctx : undefined);
  return Math.round(isMobile ? rows * 1.4 : rows);
}

/// V73-K2a — everything diff v2 hands ONE file's body, in one bag rather
/// than a dozen props. Built once at the route level from data the page
/// already has; `FileDiffBody` derives this file's `HunkView[]` from it and
/// hands that to `DiffFile`, which renders it in either layout.
export interface DiffV2Api {
  ctx: DiffCtxDial;
  noiseMode: NoiseMode;
  /// `null` until at least one file's diff has parsed — a moved-block
  /// index over nothing would label nothing and say it had looked.
  movedIndex: MovedIndex | null;
  fileNoise: readonly NoiseLabel[];
  /// Server-backed per-hunk viewed ids (`review_hunk_viewed`).
  hunkViewed: ReadonlySet<string>;
  /// V76-R2c — viewed-but-expanded hunk ids (`?hexpanded=`).
  expandedHunks: ReadonlySet<string>;
  /// V76-R2c — the file / line / inbound hunk a deep-link names. The
  /// matching hunk treats this as an implicit `?hexpanded=` courtesy so
  /// the flash row is mounted. `deepLinkCleared` is the set of section
  /// ids the user has ticked/un-ticked under this navigation — those no
  /// longer get the courtesy.
  deepLinkFile: string | null;
  deepLinkLine: number | null;
  deepLinkSide: "old" | "new" | null;
  deepLinkHunk: string | null;
  deepLinkCleared: ReadonlySet<string>;
  /// Operator folds, keyed by hunk id so a fold survives a re-render, a
  /// patchset switch that carries the hunk forward, and a layout toggle.
  folded: ReadonlySet<string>;
  /// Extra context clicked open per hunk, on top of the dial's own width.
  expand: ReadonlyMap<string, ExpandRequest>;
  drafts: DraftsState;
  /// The cursor's hunk index within THIS file, or `null` when the cursor
  /// is elsewhere.
  currentHunk: number | null;
  onParsed: (path: string, parsed: ParsedDiff) => void;
  onToggleHunkViewed: (path: string, id: string) => void;
  onToggleFold: (id: string) => void;
  /// V76-R2c — toggle the displayed collapse (fold + viewed-override).
  onToggleHunkSection: (id: string, viewed: boolean, collapsed: boolean) => void;
  onExpandHunk: (id: string, dir: "up" | "down") => void;
  /// Compose a DRAFT instead of posting (`lib/reviewDrafts.ts`). Replaces
  /// `DiffCommentsApi.onCreate` for the composer only — resolve/reply/
  /// delete/suggestion all still go straight to the server, because those
  /// act on threads that already landed.
  onDraftCreate: (
    path: string,
    side: DiffSide,
    line: number,
    lineEnd: number | undefined,
    body: string,
    intent: string,
  ) => Promise<void>;
  /// V73-K2c (kbc-hunk-turns/1) — the ONE currently-open hunk's turns panel,
  /// globally (a `kbc-hunkid/1` id already encodes its own path, so it only
  /// ever matches the ONE hunk it was computed from — `FileDiffBody` below
  /// checks membership against ITS OWN `hunkViews` before building the
  /// panel). `onToggleTurns` flips it open/closed; `null` means none open.
  turnsOpenId: string | null;
  onToggleTurns: (hunkId: string) => void;
}

export function FileDiffBody({
  repo,
  reviewId,
  ps,
  path,
  from,
  to,
  mode,
  onHunks,
  compose,
  flashThreadId,
  overlay,
  githubThreads,
  v2,
  fileStatus,
  psNumber,
  room,
}: {
  repo: string;
  reviewId: number;
  ps: string;
  path: string;
  from: string;
  to: string;
  mode: DiffMode;
  onHunks: (path: string, n: number) => void;
  compose?: { side: DiffSide; line: number; token?: number } | null;
  flashThreadId?: string | null;
  overlay?: OverlayMode;
  /// PRR-F (design-addendum-2.md §A) — every GitHub thread on the review
  /// (fetched ONCE at the top level, `ReviewDiff`'s own doc), filtered/
  /// indexed to THIS path below, only while the overlay is in the
  /// `"github"` lane.
  githubThreads?: GithubThread[];
  v2?: DiffV2Api | null;
  /// V80-M1 — this path's REAL `files_changed` row status, or `null`/
  /// absent when the path is reachable only from OUTSIDE the diff (the
  /// "All files" tree, or a deep link to a path the diff never touched).
  /// Feeds `emptyDiffView`'s `inDiff`/`deleted` facts — nothing else reads
  /// it.
  fileStatus?: string | null;
  /// V80-M1 — the resolved patchset number (never `"latest"`), for the
  /// whole-file caption's "at ps N" clause. `null`/absent degrades the
  /// caption honestly (`emptyDiffView`'s own doc).
  psNumber?: number | null;
  /// Rows to hold open while the diff loads (`roomRows`).
  room: number;
}) {
  const navigate = useNavigate();
  const { data, isLoading, error, refetch } = useDiff(repo, path, from, to);
  const parsed = useMemo(() => (data ? parseUnifiedDiff(data.diff) : null), [data]);
  // V80-F1 — the full-page diff never painted diff-LINE syntax (unlike the
  // now-retired Files-tab inline preview, `ReviewFileItem.tsx`'s
  // `ReviewAwareDiff`, which has always called this same hook): a gap this
  // unit's Files-tab-navigates redesign surfaced rather than introduced,
  // since the operator can now land here from a surface that used to
  // paint. Same hook, same shape, additive — `DiffFile`'s `highlights`
  // prop was simply never passed on this route before.
  const hasRemoves = useMemo(
    () => (parsed ? parsed.hunks.some((h) => h.lines.some((l) => l.kind === "remove")) : false),
    [parsed],
  );
  const highlights = useDiffHighlights(
    parsed ? repo : undefined,
    parsed ? path : undefined,
    { oldSha: from, newSha: to },
    { hasRemoves, parsed },
  );
  const rawComments = useReviewDiffComments(repo, reviewId, ps, path, { compose, flashThreadId, overlay });
  // V73-K2a — the composer writes a DRAFT; every other callback is
  // untouched, so a landed thread still resolves/replies/deletes against
  // the server exactly as before.
  const onDraftCreate = v2?.onDraftCreate;
  const comments: DiffCommentsApi | null = useMemo(
    () =>
      rawComments && onDraftCreate
        ? {
            ...rawComments,
            onCreate: (side: DiffSide, line: number, lineEnd: number | undefined, body: string, intent: string) =>
              onDraftCreate(path, side, line, lineEnd, body, intent),
          }
        : rawComments,
    [rawComments, onDraftCreate, path],
  );
  useEffect(() => {
    if (parsed) onHunks(path, parsed.hunks.length);
  }, [parsed, path, onHunks]);

  // V73-K2a — publish the parsed diff upward ONCE per parse. The route
  // needs it for two page-wide derivations that a per-file component
  // structurally cannot do: the moved-block index (which is about OTHER
  // files) and the hunk-id → cursor mapping.
  const onParsed = v2?.onParsed;
  useEffect(() => {
    if (parsed && onParsed) onParsed(path, parsed);
  }, [parsed, path, onParsed]);

  // V80-M1 — a real `files_changed` row names this path; absent means the
  // path is reachable only from OUTSIDE the diff. A known deletion needs
  // no fetch at all — the file cannot exist at the tip.
  const inDiff = fileStatus != null && fileStatus !== "";
  const isDeleted = inDiff && statusKind(fileStatus as string) === "deleted";
  const noRealHunks = !!parsed && parsed.hunks.length === 0 && !parsed.binary;

  // V73-K2a — the context dial. `3` needs nothing (the wire already sent
  // git's own -U3); `10`/`full` splice REAL rows out of the file at this
  // patchset's tip. `useFile` is gated on that, so the default page fires
  // no extra request per file. V80-M1 widens the gate: a file with zero
  // REAL hunks (and not already known-deleted) also needs the file, to
  // build the whole-file body — same fetch, same cache key, no duplicate
  // request.
  const wantFile = (!!v2 && dialNeedsFile(v2.ctx)) || (noRealHunks && !isDeleted);
  const fileQ = useFile(wantFile ? repo : undefined, wantFile ? path : undefined, to);
  const contentLines = useMemo(
    () =>
      fileQ.data && fileQ.data.encoding === "utf8" ? fileLines(fileQ.data.content) : null,
    [fileQ.data],
  );
  const ctxNote = v2
    ? contextCaption(v2.ctx, contentLines !== null, fileQ.isLoading)
    : null;

  // V80-M1 — "the review diff shows ANY file" (`lib/diffContext.ts`'s
  // `emptyDiffView`/`wholeFileHunk`). Only ever computed when there are no
  // real hunks; `emptyNote`/`wholeFileNote` are mutually exclusive (see
  // `DiffFile`'s own doc) and `effectiveParsed` is what actually renders —
  // `onHunks`/`onParsed` below keep reporting the REAL (possibly empty)
  // parse, so hunk-cursor stepping and the moved-block index are untouched.
  let emptyNote: string | undefined;
  let wholeFileNote: string | undefined;
  let effectiveParsed = parsed;
  if (noRealHunks && parsed) {
    const fetchState: "pending" | "missing" | "binary" | "ready" = isDeleted
      ? "missing" // unreachable — `deleted` short-circuits emptyDiffView first
      : fileQ.isLoading
        ? "pending"
        : fileQ.error
          ? "missing"
          : contentLines === null
            ? "binary"
            : "ready";
    const view = emptyDiffView({
      inDiff,
      deleted: isDeleted,
      fetch: fetchState,
      psNumber: psNumber ?? null,
      tipShaShort: to ? shortSha(to) : "",
    });
    if (view.renderBody && contentLines) {
      effectiveParsed = { ...parsed, hunks: [wholeFileHunk(contentLines)] };
      wholeFileNote = view.caption;
    } else {
      emptyNote = view.caption;
    }
  }

  const hunkViews: HunkView[] | null = useMemo(() => {
    if (!v2 || !effectiveParsed) return null;
    const threadRefs: HunkThreadRef[] = [];
    // The thread a link or `t` leads to. Its hunk opens like a linked line's does, or there is nothing to
    // land on.
    const linkedRefs: HunkThreadRef[] = [];
    for (const list of rawComments?.byLine.values() ?? []) {
      for (const c of list) {
        if (c.path !== path) continue;
        const ref: HunkThreadRef = {
          side: c.side === "old" || c.side === "new" ? c.side : null,
          line: c.resolution?.line ?? null,
        };
        threadRefs.push(ref);
        if (c.id === flashThreadId) linkedRefs.push(ref);
      }
    }
    return effectiveParsed.hunks.map((hunk, i) => {
      const id = hunkId(path, hunk);
      const noise = classifyHunk(path, hunk, v2.fileNoise, v2.movedIndex);
      const byNoise = noiseCollapses(v2.noiseMode, noise);
      const folded = v2.folded.has(id);
      const viewed = v2.hunkViewed.has(id);
      const deepSpan =
        v2.deepLinkSide === "old"
          ? hunkOldSpan(hunk)
          : v2.deepLinkSide === "new"
            ? hunkNewSpan(hunk)
            : null;
      const isDeepLinkHunk =
        (v2.deepLinkHunk != null && v2.deepLinkHunk === id) ||
        (linkedRefs.length > 0 && hunkHasThreads(hunk, linkedRefs)) ||
        (v2.deepLinkFile === path &&
          v2.deepLinkLine != null &&
          deepSpan != null &&
          v2.deepLinkLine >= deepSpan.start &&
          v2.deepLinkLine <= deepSpan.end);
      const collapse = hunkCollapse({
        viewed,
        folded,
        byNoise,
        expanded: deepLinkExpands(
          v2.expandedHunks.has(id),
          isDeepLinkHunk,
          v2.deepLinkCleared.has(id),
        ),
      });
      const expanded = expandHunk(hunk, contentLines, combineExpand(v2.ctx, v2.expand.get(id)));
      const span = hunkNewSpan(hunk);
      const stats = hunkStats(hunk);
      const threadCount = hunkThreadCount(hunk, threadRefs);
      return {
        id,
        index: i,
        header: hunk.header,
        additions: stats.additions,
        deletions: stats.deletions,
        viewed,
        hasThreads: hunkHasThreads(hunk, threadRefs),
        threadCount,
        draftCount: span
          ? draftsInSpan(v2.drafts, path, "new", span.start, span.end).length
          : 0,
        noise,
        lines: expanded.lines,
        addedBefore: expanded.addedBefore,
        addedAfter: expanded.addedAfter,
        moreAbove: expanded.moreAbove,
        moreBelow: expanded.moreBelow,
        collapsed: collapse.collapsed,
        collapsedBy: collapse.collapsedBy,
      };
    });
  }, [v2, effectiveParsed, path, contentLines, rawComments?.byLine, flashThreadId]);

  // PRR-U9 (design-addendum-2.md §D) — diagnostics for this file. `useDiagnostics`
  // gates its own fetch on the repo's intel provider covering `path`'s
  // language, so this is a no-op query object (no request fired) for the
  // common case. `FileDiffBody` only ever mounts once this file's SECTION
  // has actually expanded (`LazyDiffSection`'s `useInViewOnce` gate, or the
  // always-expanded single-file focus view) — that's the "lazily fetched
  // when the file section first expands" contract, no extra plumbing here.
  const diagnostics = useDiagnostics(repo, path);
  const diagView = useMemo(
    () => buildDiagnosticsView(diagnostics.covered, diagnostics.data, diagnostics.isLoading),
    [diagnostics.covered, diagnostics.data, diagnostics.isLoading],
  );
  const diagChip = diagnosticsChipText(diagView);
  // Line marks are gated behind the overlay selector's own "diagnostics"
  // lane (design-addendum-2 §D) — computed only while `overlay ===
  // "diagnostics"`, `null` otherwise so `DiffFile`/the hunk renderers never
  // even see a stale map from a previous overlay mode.
  const diagByLine = useMemo(
    () => (overlay === "diagnostics" && diagView.rows ? diagnosticGutterMarks(diagView.rows) : null),
    [overlay, diagView.rows],
  );
  // S2-C — clicking the diagnostics chip toggles the SAME `DiagnosticsCard`
  // component the Reader's inspector rail mounts (`InspectorRail.tsx`'s
  // `diagnosticsCard` slot) open below this file's header, so the "Fixes"
  // quick-fixes affordance (`DiagnosticsCard`'s own doc) is available in
  // BOTH contexts off the ONE shared component — no second copy to keep in
  // sync. `useDiagnostics` above already fetched/cached this file's rows
  // (same TanStack Query key), so mounting the card here is a cache hit,
  // not a second network round trip.
  const [diagCardOpen, setDiagCardOpen] = useState(false);
  function onDiagJumpLine(line: number) {
    navigate(codeUrl({ repo, path, ref: to, line }));
  }

  // PRR-F (design-ui.md §12.2, "Reviewer X-ray") — same lazy-on-expand
  // contract as diagnostics above: `FileDiffBody` only mounts once this
  // file's section is in view, so this fetch is naturally deferred with no
  // extra plumbing. Independent of the overlay lane — the chip is a file-
  // header fact, not a thread/gutter overlay.
  const impactQ = useReviewImpact(repo, reviewId, path, true);
  const impactChip = impactChipText(impactQ.data);
  function onImpactClick() {
    const sym = topChangedSymbol(impactQ.data);
    if (!sym) return;
    navigate(codeUrl({ repo, path, ref: to, line: sym.line }));
  }

  // PRR-F (design-addendum-2.md §A) — GitHub-origin cards, own exclusive
  // overlay lane (`githubThreadVisibleInOverlay`'s own doc).
  const githubByLine = useMemo(
    () =>
      githubThreads && githubThreadVisibleInOverlay(overlay ?? "all")
        ? indexGithubThreadsByLine(githubThreads, path)
        : null,
    [githubThreads, overlay, path],
  );
  const githubOrphans = useMemo(
    () =>
      githubThreads && githubThreadVisibleInOverlay(overlay ?? "all")
        ? githubOrphansForPath(githubThreads, path)
        : [],
    [githubThreads, overlay, path],
  );

  // V73-K2c (kbc-hunk-turns/1) — the currently-open hunk's turns panel,
  // scoped to whether IT belongs to this file at all (`hunkId` already
  // factors in `path`, so it can only ever match one file's own
  // `hunkViews`). Mounting `<HunkTurnsPanel>` here IS the on-demand fetch
  // trigger — never built for a hunk nobody asked about.
  const turnsOpenHunkId =
    v2?.turnsOpenId && hunkViews?.some((hv) => hv.id === v2.turnsOpenId) ? v2.turnsOpenId : null;
  const turnsPanelNode = turnsOpenHunkId ? (
    <HunkTurnsPanel repo={repo} reviewId={reviewId} ps={ps} hunkId={turnsOpenHunkId} />
  ) : null;

  if (isLoading) return <DiffRoom rows={room} />;
  if (error) {
    return (
      <div className="kbc-diff kbc-diff--error">
        <StateCard
          size="inline"
          kind="degraded"
          title="This file's changes did not load"
          reason={(error as Error).message}
          actions={[{ label: "Try again", key: "retry-diff", onClick: () => void refetch() }]}
        />
      </div>
    );
  }
  if (!parsed) return null;
  // `effectiveParsed` only ever diverges from `parsed` inside the
  // `noRealHunks && parsed` branch above, so it is null here IFF `parsed`
  // is — but that's a runtime fact, not one `let`-narrowing can see, so
  // spell it out for the type checker rather than asserting it away.
  const finalParsed = effectiveParsed ?? parsed;
  return (
    <>
    {ctxNote && (
      <p className="kbc-rdiff__ctx-note" role="status" data-kbc-rdiff-ctx-note>
        {ctxNote}
      </p>
    )}
    <DiffFile
      path={path}
      parsed={finalParsed}
      mode={mode}
      comments={comments}
      highlights={highlights}
      hunkViews={hunkViews}
      emptyNote={emptyNote}
      wholeFileNote={wholeFileNote}
      currentHunk={v2?.currentHunk ?? null}
      onHunkFold={(hi) => {
        const view = hunkViews?.[hi];
        if (view) v2?.onToggleHunkSection(view.id, view.viewed, view.collapsed);
      }}
      onHunkViewed={(hi) => {
        const view = hunkViews?.[hi];
        if (view) v2?.onToggleHunkViewed(path, view.id);
      }}
      onHunkExpand={(hi, dir) => {
        const view = hunkViews?.[hi];
        if (view) v2?.onExpandHunk(view.id, dir);
      }}
      onHunkTurns={(hi) => {
        const view = hunkViews?.[hi];
        if (view) v2?.onToggleTurns(view.id);
      }}
      turnsOpenId={turnsOpenHunkId}
      turnsPanel={turnsPanelNode}
      diagnosticsChip={diagChip}
      diagnosticsByLine={diagByLine}
      onDiagnosticsClick={() => setDiagCardOpen((v) => !v)}
      diagnosticsCardOpen={diagCardOpen}
      diagnosticsCard={
        <DiagnosticsCard repo={repo} path={path} onJumpLine={onDiagJumpLine} reviewId={reviewId} />
      }
      impactChip={impactChip}
      onImpactClick={onImpactClick}
      githubByLine={githubByLine}
      githubOrphans={githubOrphans}
    />
    </>
  );
}

export function LazyDiffSection({
  repo,
  reviewId,
  ps,
  file,
  from,
  to,
  mode,
  collapsed,
  collapsedBy,
  current,
  checked,
  focusHref,
  onHunks,
  onToggleViewed,
  onToggleCollapse,
  compose,
  flashThreadId,
  overlay,
  githubThreads,
  v2,
  eager,
  psNumber,
  isMobile,
}: {
  repo: string;
  reviewId: number;
  ps: string;
  file: ReviewFileRow;
  from: string;
  to: string;
  mode: DiffMode;
  collapsed: boolean;
  collapsedBy?: "fold" | "noise" | "viewed" | null;
  current: boolean;
  checked: boolean;
  focusHref: string;
  onHunks: (path: string, n: number) => void;
  onToggleViewed: (file: ReviewFileRow) => void;
  onToggleCollapse: () => void;
  compose?: { side: DiffSide; line: number; token?: number } | null;
  flashThreadId?: string | null;
  overlay?: OverlayMode;
  githubThreads?: GithubThread[];
  v2?: DiffV2Api | null;
  /// Mount the body without waiting for IntersectionObserver — used for a
  /// deep-link target so the flash row exists as soon as the diff loads.
  /// Phone layout, read ONCE at the stream root (one matchMedia listener,
  /// not one per file section).
  isMobile: boolean;
  eager?: boolean;
  /// V80-M1 — the resolved patchset number, forwarded verbatim to
  /// `FileDiffBody`'s whole-file caption. `fileStatus` is not a separate
  /// prop here: `file` (a real `ordered` row in this stream) already
  /// carries it.
  psNumber?: number | null;
}) {
  const { ref, inView } = useInViewOnce();
  const room = roomRows(file, v2?.ctx, isMobile);
  // v0.47 SH — ticking "viewed" from the PINNED header collapses a file the
  // reader is mid-way through; the page shrinks under the scroller. Once the
  // collapse has rendered, put the collapsed section's header back at the pin
  // line so the next file's header lands where the collapsed one was pinned.
  const toggleViewedKeepingPin = (f: ReviewFileRow, from: HTMLElement) => {
    const section = from.closest<HTMLElement>("[data-kbc-rdiff-file]");
    onToggleViewed(f);
    if (!section) return;
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (section.getAttribute("data-kbc-rdiff-collapsed") !== "1") return;
        const root = section.closest("[data-kbc-rdiff]") as HTMLElement | null;
        const stick = parseFloat(root?.style.getPropertyValue("--rdiff-stick-top") ?? "") || 0;
        const scroller = section.closest(".kbc-approute") as HTMLElement | null;
        if (!scroller) return;
        const delta = stuckScrollDelta(section.getBoundingClientRect().top - scroller.getBoundingClientRect().top, stick);
        if (delta !== 0) scroller.scrollTop += delta;
      }),
    );
  };
  return (
    <section
      ref={ref}
      className={"kbc-rdiff__section" + (current ? " kbc-rdiff__section--current" : "")}
      data-kbc-rdiff-file={file.path}
      data-kbc-rdiff-collapsed={collapsed ? "1" : "0"}
      data-kbc-rdiff-collapsed-by={collapsedBy ?? undefined}
    >
      <header className="kbc-rdiff__section-head" data-kbc-rdiff-section={file.path}>
        <button
          type="button"
          className="kbc-rdiff__collapse"
          onClick={onToggleCollapse}
          aria-expanded={!collapsed}
          title={collapsed ? "Expand" : "Collapse"}
          data-kbc-rdiff-collapse={file.path}
        >
          {collapsed ? <Icon.Expand /> : <Icon.Collapse />}
        </button>
        {/* V80-R4 — cues grouped instead of one flat run: STATUS+± (this
            file's own change) | VIEWED (the reviewer's own progress).
            `trust`/diagnostics/impact chips live one level down, in the
            expanded body's own `DiffFileHeader` — `FileHeaderLegend`
            below explains both groups together, since they read as one
            composite row. */}
        {isMobile ? (
          <PhonePath path={file.path} />
        ) : (
          <span className="kbc-rdiff__section-path">{file.path}</span>
        )}
        <span className="kbc-rdiff__file-cues kbc-rdiff__file-cues--status">
          <span className="kbc-review__file-stats">
            <span className="kbc-review__file-add">+{file.additions}</span>{" "}
            <span className="kbc-review__file-del">−{file.deletions}</span>
          </span>
        </span>
        <span className="kbc-rdiff__file-cues kbc-rdiff__file-cues--viewed">
          <label
            className={
              "kbc-review__file-viewed" +
              (isMobile ? "" : " kbc-rdiff__viewed" + (checked ? " is-checked" : ""))
            }
            onClick={(e) => e.stopPropagation()}
          >
            <input
              type="checkbox"
              checked={checked}
              onChange={(e) => toggleViewedKeepingPin(file, e.currentTarget)}
              aria-label={checked ? "mark unviewed" : "mark viewed"}
              data-kbc-review-viewed={file.path}
            />
            {/* DK-CODEREV-B: desktop draws the REAL checkbox as an Eye check (the
                input stays in the DOM, stretched over the glyph at opacity 0, so a
                click, `Space v` and the e2e `.check()` all hit it). */}
            {!isMobile && <Icon.Eye className="kbc-rdiff__viewed-glyph" aria-hidden="true" />}
          </label>
          {!isMobile && (
            <Link
              to={focusHref}
              className="kbc-rdiff__focus"
              aria-label="focus"
              title="Focus this file"
              data-kbc-rdiff-focus={file.path}
            >
              <Icon.Frame aria-hidden="true" />
            </Link>
          )}
        </span>
        {isMobile ? <PhoneHeadMore path={file.path} focusHref={focusHref} /> : <FileHeaderLegend />}
      </header>
      {!collapsed && (
        <div className="kbc-rdiff__section-body">
          {inView || eager ? (
            <FileDiffBody
              repo={repo}
              reviewId={reviewId}
              ps={ps}
              path={file.path}
              from={from}
              to={to}
              mode={mode}
              onHunks={onHunks}
              compose={compose}
              flashThreadId={flashThreadId}
              overlay={overlay}
              githubThreads={githubThreads}
              v2={v2}
              fileStatus={file.status}
              psNumber={psNumber}
              room={room}
            />
          ) : (
            <DiffRoom rows={room} />
          )}
        </div>
      )}
    </section>
  );
}
