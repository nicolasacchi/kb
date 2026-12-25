import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { useStickyOffset } from "../hooks/useStickyOffset";
import type { ReviewDetailPr, ReviewFileRow } from "../api/types";
import {
  useReviewComments,
  useReviewFindingDispositionMutations,
} from "../hooks/useReviewComments";
import {
  useDeleteReviewHunkViewed,
  useDeleteReviewViewed,
  useGithubThreads,
  usePutReviewHunkViewed,
  usePutReviewViewed,
  useReview,
  useReviewFiles,
  useReviewFindings,
  useReviewInterdiff,
  useReviewSince,
  useReviewPseudoList,
  useReviewReadingOrder,
} from "../hooks/useReviews";
import { useReviewAllFiles } from "../hooks/useReviewAllFiles";
import { buildAllFilesTree } from "../lib/reviewFileTree";
import { indexThreads, type DiffSide } from "../lib/reviewComments";
import type { ParsedDiff } from "../lib/diff";
import {
  buildThreadStops,
  nextUnviewedFileIdx,
  reduceDiffKeys,
  stepThreadStop,
  type DiffKeysAction,
  type DiffKeysState,
  initialDiffKeysState,
} from "../lib/diffKeys";
import {
  dispositionLabel,
  findingsByAnnotationId,
  findingsBySlug,
  nextOverlayMode,
  type FindingDisposition,
} from "../lib/diffFindings";
import { buildTourStops, clampTourStep } from "../lib/reviewTour";
import { mergeCurrentSearch, nextDiffCtx, reviewDiffHref, reviewUrl } from "../lib/codeUrl";
import { setCurrentReview } from "../lib/currentReview";
import { humanOpenThreads } from "../lib/reviewRoom";
// V73-K2a — diff v2's four pure halves: hunk identity, noise labels, the
// context dial, the drafts tray. Each is unit-pinned in its own file; this
// route only wires them together.
import {
  deepLinkFileTarget,
  deepLinkNavKey,
  fileCollapse,
  hunkCollapse,
  reduceCollapseTick,
  reduceDeepLinkCourtesy,
  toggleSectionCollapse,
  withDeepLinkTarget,
  type DeepLinkCourtesyState,
} from "../lib/collapseOnTick";
import { cursorAt, holdInPlace, READER_ACTS, showCursor, type ShownCursor } from "../lib/diffLanding";
import { hunkId } from "../lib/diffHunks";
import {
  buildMovedIndex,
  classifyFile,
  classifyHunk,
  nextNoiseMode,
  noiseCensus,
  type MovedIndex,
  type NoiseLabel,
  type NoiseMode,
} from "../lib/diffNoise";
import { EXPAND_STEP, type ExpandRequest } from "../lib/diffContext";
import {
  clearDrafts,
  draftCountByPath,
  draftsToBatch,
  loadDrafts,
  newDraftId,
  removeDraft,
  saveDrafts,
  upsertDraft,
  EMPTY_DRAFTS,
  type DraftsState,
  type ReviewDraft,
} from "../lib/reviewDrafts";
import { mapChapters, type MapRowState } from "../lib/reviewMapColumn";
import { pseudoPath } from "../lib/pseudoFiles";
import { postAnnotationsBatch } from "../api/client";
import { useConfirm } from "../components/ConfirmProvider";
import { useIsMobile } from "../hooks/useIsMobile";
import { useQueryClient } from "@tanstack/react-query";
import { speedFilterItems } from "../lib/speedSearch";
import { useCommandHandlers, useCommandScope } from "../commands/CommandRoot";
import { toast } from "../lib/toast";
import "../styles/reviews.css";
// V73-K2b — the route's own center renderers and pure helpers, extracted
// verbatim. `ReviewDiff` below is the SHELL: queries, page-wide derivations,
// the URL writers and the command handlers.
import { type DiffV2Api } from "./reviewDiff/DiffSections";
import ReviewDiffCenter from "./reviewDiff/ReviewDiffCenter";
import ReviewDiffRail from "./reviewDiff/ReviewDiffRail";
import ReviewDiffToolbar from "./reviewDiff/ReviewDiffToolbar";
import { useDraftsHeight } from "./reviewDiff/draftsHeight";
import { cssAttr, msg, orderedRows, splatPath } from "./reviewDiff/helpers";
import { useReviewDiffState } from "./reviewDiff/useReviewDiffState";
import { rangeFileRows } from "../lib/reviewSince";
import type { ReviewFileTreeHandle } from "../components/reviews/ReviewFileTree";
import type { ReviewMapSplitHandle } from "../components/reviews/ReviewMapSplit";
import { StateCard } from "@kb/ui/StateCard";
import DiffPageSkeleton from "./reviewDiff/DiffPageSkeleton";

/// `/r/:repo/~reviews/:id/diff` and `/r/:repo/~reviews/:id/diff/*`.
/// Query: `ps` `view` `line` `side` `file` `thread` `finding` `overlay`
/// (PRR-U3). `?thread=`/`?finding=` are parsed and kept; scrolling a thread
/// is V4.C4, extended by PRR-U3 to also drive `t`/`T` stepping through the
/// SAME flash machinery. When `line`+`side` are also present this page
/// falls back to the line flash.

// V70-A5 — the private 500 ms chord machine that used to live here is GONE.
// It was one of three chord machines with three different timeout policies
// (this one 500 ms, the CM6 buffer's never, kb's own SPA 800 ms).
// `commands/CommandRoot.tsx` now owns the single pending-chord state for the
// whole app on vim's policy — a prefix never expires by itself, Escape
// cancels — and this route owns HANDLERS, not keys.


/// How long the page waits for the reading order before it shows the files in the order it has.
const ORDER_WAIT_MS = 600;

/// Tries, 150 ms apart, for a linked thread or line to appear. A big file takes a few seconds to load.
const LAND_TRIES = 40;

function flash(el: HTMLElement) {
  el.classList.add("kbc-rdiff__flash");
  window.setTimeout(() => el.classList.remove("kbc-rdiff__flash"), 1400);
}

export default function ReviewDiff() {
  const rootRef = useStickyOffset();
  const { repo = "", id: idParam = "" } = useParams<{ repo: string; id: string }>();
  const focusPath = splatPath(useParams()["*"] ?? "");
  const single = focusPath.length > 0;
  const id = Number(idParam);
  const idOk = Number.isFinite(id) && id > 0;
  const navigate = useNavigate();
  const treeHandle = useRef<ReviewFileTreeHandle | null>(null);
  const splitHandle = useRef<ReviewMapSplitHandle | null>(null);
  // V73-K2b — every `?param=` this route reads or writes lives in ONE hook.
  // A `?ps=a..b` range is the INTERDIFF, which is a different route with a
  // different, thinner file row — see `files` below for the honest degrade
  // that entails.
  const {
    psSel,
    psRange,
    psQuery,
    ctxDial,
    noiseMode,
    filesMode,
    mapParamOpen,
    hunkParam,
    line,
    side,
    fileHint,
    threadId,
    findingParam,
    overlay,
    mode,
    tourParamOn,
    expandedFiles,
    expandedHunks,
    setParam,
    setPs,
    setCtx,
    setNoiseMode,
    setFilesMode,
    setMapOpen,
    setView,
    setOverlay,
    setTourParam,
    withQuery,
    setExpanded,
  } = useReviewDiffState();

  const reviewQ = useReview(repo, idOk ? id : undefined);
  const filesQ = useReviewFiles(repo, idOk ? id : undefined, psQuery);
  const orderQ = useReviewReadingOrder(repo, idOk ? id : undefined, true);
  // V73-K2c (kbc-pseudo/1) — the map column's chapter zero. 404→null degrade
  // (older server) mirrors every other optional review surface's own hook.
  const pseudoQ = useReviewPseudoList(repo, idOk ? id : undefined, psQuery, true);
  const commentsQ = useReviewComments(repo, idOk ? id : undefined, psQuery, true);
  const findingsQ = useReviewFindings(repo, idOk ? id : undefined, { ps: psQuery });
  const dispositionMut = useReviewFindingDispositionMutations(repo, idOk ? id : 0);
  const putViewed = usePutReviewViewed(repo, id);
  const delViewed = useDeleteReviewViewed(repo, id);
  const putHunkViewed = usePutReviewHunkViewed(repo, id);
  const delHunkViewed = useDeleteReviewHunkViewed(repo, id);
  const confirm = useConfirm();
  const isMobile = useIsMobile();
  const queryClient = useQueryClient();
  // V73-K2a — the interdiff arm of the patchset switcher. Only fires for a
  // `?ps=a..b` range; `useReviewInterdiff`'s own `enabled` gate keeps the
  // ordinary single-patchset page at exactly the request count it had.
  const interdiffQ = useReviewInterdiff(repo, idOk ? id : undefined, psRange?.from, psRange?.to, psRange !== null);
  // v0.44 F9b — the rebase-aware author delta for the SAME pair, behind the
  // toolbar's "Author changes only" switch (the InterdiffPanel's own switch,
  // shared helpers). Component state: it is a view filter, not a location.
  const sinceQ = useReviewSince(
    repo,
    idOk ? id : undefined,
    psRange ? `ps${psRange.from}` : undefined,
    psRange ? `ps${psRange.to}` : undefined,
    psRange !== null,
  );
  const [authorOnly, setAuthorOnly] = useState(false);
  // PRR-F (design-addendum-2.md §A) — fetched ONCE here (the review's
  // `pr_number`, once known), then threaded down to every `FileDiffBody` —
  // one request for the whole page, not one per file.
  const reviewPrNumber = (reviewQ.data as ReviewDetailPr | undefined)?.pr_number;
  const reviewGithubThreadsQ = useGithubThreads(repo, idOk ? id : undefined, reviewPrNumber);
  // The reading order sorts the files. Showing them before it arrives moves every file once.
  const [orderLate, setOrderLate] = useState(false);
  useEffect(() => {
    const t = window.setTimeout(() => setOrderLate(true), ORDER_WAIT_MS);
    return () => window.clearTimeout(t);
  }, []);
  const loading = reviewQ.isLoading || filesQ.isLoading || (orderQ.isLoading && !orderLate);

  // PRR-U3 — findings joined by annotation id / slug (see
  // `lib/diffFindings.ts`'s module doc for the join rationale).
  const findingsById = useMemo(
    () => findingsByAnnotationId(findingsQ.data?.findings ?? []),
    [findingsQ.data],
  );
  const findingsSlugMap = useMemo(
    () => findingsBySlug(findingsQ.data?.findings ?? []),
    [findingsQ.data],
  );
  const threadsByPath = useMemo(() => {
    const m = new Map<string, { id: string }[]>();
    for (const g of commentsQ.data?.groups ?? []) m.set(g.path, g.comments.map((c) => ({ id: c.id })));
    return m;
  }, [commentsQ.data]);
  const findingSeverityByThreadId = useMemo(() => {
    const m = new Map<string, string>();
    for (const f of findingsQ.data?.findings ?? []) m.set(f.annotation_id, f.severity);
    return m;
  }, [findingsQ.data]);
  const [composeReq, setComposeReq] = useState<{
    path: string;
    side: DiffSide;
    line: number;
    token: number;
  } | null>(null);

  // V73-K2a — in RANGE mode the rows come from `GET .../interdiff`, whose
  // `ReviewInterdiffFile` carries no viewed/annotation fields at all. They
  // are filled with honest absence (`viewed:false`, `blob_sha:""`,
  // `open_annotations:0`) and the toolbar captions the mode, rather than
  // rendering a zeroed viewed column that would read as "nothing viewed."
  const files: ReviewFileRow[] = useMemo(() => {
    if (psRange) {
      return rangeFileRows(interdiffQ.data?.files ?? [], sinceQ.data, authorOnly).map((f) => ({
        path: f.path,
        old_path: f.old_path,
        status: f.status,
        additions: f.additions,
        deletions: f.deletions,
        blob_sha: "",
        viewed: false,
        viewed_stale: false,
        open_annotations: 0,
      }));
    }
    return filesQ.data?.files ?? [];
  }, [psRange, interdiffQ.data, sinceQ.data, authorOnly, filesQ.data]);
  const stops = orderQ.data === null || orderQ.data === undefined ? null : orderQ.data.stops;
  const ordered = useMemo(() => orderedRows(files, stops), [files, stops]);
  const paths = useMemo(() => ordered.map((f) => f.path), [ordered]);

  // V80-M1 — threads/findings anchored on a path `files_changed` never
  // named. A thread is never hidden because its file has no hunks (this
  // module's own "Why"), so these are surfaced in the map column's small
  // "outside the diff" group REGARDLESS of `filesMode` — discoverable in
  // `Changed` mode too, not only after switching to `All files`.
  const outsideDiffFiles = useMemo(() => {
    const changed = new Set(paths);
    const out: { path: string; count: number }[] = [];
    for (const [path, threads] of threadsByPath) {
      if (changed.has(path) || threads.length === 0) continue;
      out.push({ path, count: threads.length });
    }
    out.sort((a, b) => a.path.localeCompare(b.path));
    return out;
  }, [paths, threadsByPath]);

  // PRR-U3 — `t`/`T` stop list: severity-ordered findings then comments,
  // per file, in `paths` order, overlay-filtered.
  const threadStops = useMemo(
    () => buildThreadStops(paths, threadsByPath, findingSeverityByThreadId, overlay),
    [paths, threadsByPath, findingSeverityByThreadId, overlay],
  );

  // PRR-F (design-ui.md §12.3, "Guided review tour") — fuses reading-order
  // (`paths`, already computed above) with findings (`findingsQ.data`,
  // already fetched for the overlay) into one flat stop list; NO new fetch.
  // State is client-only: `?tour=1` seeds the INITIAL on/off, the step
  // index lives in plain component state (this unit's own brief).
  // V80-M4 — "the guided tour mentions human threads": every open human
  // thread joins the tour as its own stop (see `buildTourStops`'s own doc),
  // derived from the SAME `commentsQ.data` this route already fetched for
  // the diff's own comment overlay — no new fetch.
  const humanThreadStops = useMemo(() => humanOpenThreads(commentsQ.data), [commentsQ.data]);
  const tourStops = useMemo(
    () => buildTourStops(paths, findingsQ.data?.findings ?? [], humanThreadStops),
    [paths, findingsQ.data, humanThreadStops],
  );
  const [tourOn, setTourOnState] = useState(() => tourParamOn);
  const [tourStepIdx, setTourStepIdx] = useState(0);

  const [keys, setKeys] = useState<DiffKeysState>(initialDiffKeysState);
  const [hunkMap, setHunkMap] = useState<Record<string, number>>({});
  const hunkCounts = useMemo(() => paths.map((p) => hunkMap[p] ?? 0), [paths, hunkMap]);

  // --- V73-K2a — diff v2 page state ------------------------------------
  //
  // Everything DURABLE is in the URL (`?ps=`/`?ctx=`/`?noise=`/`?map=`/
  // `?file=`/`?hunk=`). What lives in component state below is either
  // fetched-and-derived (`parsedByPath`) or an ephemeral per-visit
  // interaction (a fold, a click-to-expand) that a reload is entitled to
  // reset. Drafts are the one exception and they carry their own storage
  // with a stated lifetime (`lib/reviewDrafts.ts`).
  const [parsedByPath, setParsedByPath] = useState<Map<string, ParsedDiff>>(new Map());
  const [folded, setFolded] = useState<Set<string>>(new Set());
  const [expandByHunk, setExpandByHunk] = useState<Map<string, ExpandRequest>>(new Map());
  // V73-K2c (kbc-hunk-turns/1) — at most ONE hunk's turns panel open at a
  // time, globally (a `kbc-hunkid/1` id already encodes its own path, so
  // there is never an ambiguity about which file it belongs to). Browser-
  // local, ephemeral state, same posture `folded`/`expandByHunk` above
  // already take — a reload is entitled to reset it, and mounting the panel
  // IS the fetch trigger (never auto-fetched for every hunk).
  const [turnsOpenId, setTurnsOpenId] = useState<string | null>(null);
  const [drafts, setDrafts] = useState<DraftsState>(EMPTY_DRAFTS);
  const [draftsOpen, setDraftsOpen] = useState(false);
  const [publishing, setPublishing] = useState(false);

  // Drafts are per (repo, review) and restored on mount — the reload
  // survival the brief asks for, and the reason the tray says "this tab".
  useEffect(() => {
    if (!idOk) return;
    setDrafts(loadDrafts(repo, id));
  }, [repo, id, idOk]);
  useEffect(() => {
    if (!idOk) return;
    saveDrafts(repo, id, drafts);
  }, [repo, id, idOk, drafts]);

  const onParsed = useCallback((path: string, parsed: ParsedDiff) => {
    setParsedByPath((m) => (m.get(path) === parsed ? m : new Map(m).set(path, parsed)));
  }, []);

  // The moved-block index is page-wide by nature (a block "moved" INTO
  // another file), so it lives here and is honest about being computed
  // over the files actually loaded — `lib/diffNoise.ts`'s own header.
  const movedIndex: MovedIndex | null = useMemo(
    () => (parsedByPath.size === 0 ? null : buildMovedIndex(parsedByPath)),
    [parsedByPath],
  );
  const fileNoiseByPath = useMemo(() => {
    const m = new Map<string, NoiseLabel[]>();
    for (const f of files) {
      m.set(
        f.path,
        classifyFile({
          path: f.path,
          status: f.status,
          additions: f.additions,
          deletions: f.deletions,
        }),
      );
    }
    return m;
  }, [files]);

  /// The page-wide noise census — every hunk the page has PARSED, with its
  /// labels. Reported in the toolbar so "collapse noise" never hides a
  /// number.
  const noiseStats = useMemo(() => {
    const perHunk: NoiseLabel[][] = [];
    for (const [path, parsed] of parsedByPath) {
      const fileLabels = fileNoiseByPath.get(path) ?? [];
      for (const hunk of parsed.hunks) {
        perHunk.push(classifyHunk(path, hunk, fileLabels, movedIndex));
      }
    }
    return noiseCensus(perHunk);
  }, [parsedByPath, fileNoiseByPath, movedIndex]);

  const hunkViewedSet = useMemo(
    () => new Set((filesQ.data?.hunks_viewed ?? []).map((h) => h.hunk_id)),
    [filesQ.data],
  );
  const expandedFileSet = useMemo(() => new Set(expandedFiles), [expandedFiles]);
  const expandedHunkSet = useMemo(() => new Set(expandedHunks), [expandedHunks]);

  // Inbound `?hunk=` at THIS navigation, snapshotted on first render.
  // The cursor later echoes the current hunk into `?hunk=` (`setParam`
  // below); that write is view state, not a new deep-link, and must not
  // keep the current hunk expanded after a tick.
  const [landedHunk] = useState(() => hunkParam || null);
  const [courtesy, setCourtesy] = useState<DeepLinkCourtesyState>(() => ({
    key: deepLinkNavKey({
      line,
      side,
      file: focusPath || fileHint || null,
      hunk: landedHunk,
      thread: threadId,
      finding: findingParam,
    }),
    cleared: new Set<string>(),
  }));

  function writeExpanded(files: ReadonlySet<string>, hunks: ReadonlySet<string>) {
    setExpanded([...files], [...hunks]);
  }
  const draftsByPath = useMemo(() => draftCountByPath(drafts), [drafts]);

  // Who may scroll this page: see `lib/diffLanding.ts`.
  const cursorMoved = useRef(false);
  const shownCursor = useRef<ShownCursor | null>(null);
  const readerActs = useRef(0);
  const endHold = useRef<(() => void) | null>(null);
  useEffect(() => {
    const acted = () => {
      readerActs.current += 1;
    };
    for (const type of READER_ACTS) {
      window.addEventListener(type, acted, { passive: true, capture: true });
    }
    return () => {
      for (const type of READER_ACTS) window.removeEventListener(type, acted, true);
      endHold.current?.();
    };
  }, []);

  /// Put the page on an element a link named, and keep it there while the files around it load. The hunk
  /// cursor goes along without a scroll of its own.
  const landOn = useCallback(
    (find: () => HTMLElement | null, block: "center" | "start") => {
      const el = find();
      if (!el) return;
      endHold.current?.();
      el.scrollIntoView({ block });
      const scroller = el.closest<HTMLElement>(".kbc-approute");
      const page = el.closest<HTMLElement>("[data-kbc-rdiff]");
      endHold.current = scroller && page ? holdInPlace(find, scroller, page) : null;

      const file = el.closest("[data-kbc-rdiff-file]");
      const path = file?.getAttribute("data-kbc-rdiff-file") ?? "";
      const hunk = el.closest(".kbc-diff__hunk, .kbc-sdiff__hunk");
      const hunkIdx =
        file && hunk
          ? Math.max(0, [...file.querySelectorAll(".kbc-diff__hunk, .kbc-sdiff__hunk")].indexOf(hunk))
          : 0;
      cursorMoved.current = true;
      shownCursor.current = { at: cursorAt(mode, path, hunkIdx), part: "hunk", acts: readerActs.current };
      setKeys((s) => {
        const fileIdx = s.files.indexOf(path);
        if (fileIdx < 0 || (s.cursor.fileIdx === fileIdx && s.cursor.hunkIdx === hunkIdx)) return s;
        return { ...s, cursor: { fileIdx, hunkIdx } };
      });
    },
    [mode],
  );

  const apply = useCallback(
    (action: DiffKeysAction) => {
      cursorMoved.current = true;
      setKeys((s) => reduceDiffKeys(s, action, hunkCounts));
    },
    [hunkCounts],
  );

  useEffect(() => {
    const moved = cursorMoved.current;
    setKeys((s) => {
      const next = reduceDiffKeys(s, { type: "setFiles", files: paths }, hunkCounts);
      // A cursor nobody has moved belongs to the top of the list, also after the list was sorted.
      return moved ? next : { ...next, cursor: { fileIdx: 0, hunkIdx: 0 } };
    });
    // hunkCounts omitted: setFiles ignores them; listing them would reset the cursor on every fetch.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [paths]);

  const seeded = useRef(false);
  useEffect(() => {
    if (seeded.current || paths.length === 0) return;
    const hint = focusPath || fileHint;
    if (hint) {
      const idx = paths.indexOf(hint);
      if (idx >= 0) apply({ type: "gotoFile", fileIdx: idx });
    }
    seeded.current = true;
  }, [paths, focusPath, fileHint, apply]);

  // Single-file URL is the source of truth for the cursor file (not hunk).
  useEffect(() => {
    if (!single || !focusPath || paths.length === 0) return;
    const idx = paths.indexOf(focusPath);
    if (idx >= 0 && idx !== keys.cursor.fileIdx) apply({ type: "gotoFile", fileIdx: idx });
  }, [single, focusPath, paths, apply, keys.cursor.fileIdx]);

  // PRR-F — landing directly on `?tour=1` (e.g. `ReviewHeader`'s "Guided
  // tour" link) seeds `tourOn` from the URL but has never actually STEPPED
  // to stop 0 — one-shot, same ref-guarded seeding idiom as `seeded` above,
  // fires once `tourStops` has something to land on.
  const seededTour = useRef(false);
  useEffect(() => {
    if (seededTour.current || tourStops.length === 0) return;
    seededTour.current = true;
    if (tourOn) goToTourStep(0);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tourStops]);

  const onHunks = useCallback((path: string, n: number) => {
    setHunkMap((m) => (m[path] === n ? m : { ...m, [path]: n }));
  }, []);

  const viewedCount = files.filter((f) => f.viewed && !f.viewed_stale).length;
  const filesCount = files.length;
  const pct = filesCount > 0 ? Math.round((viewedCount / filesCount) * 100) : 0;

  const baseSha = filesQ.data?.base_sha;
  const tipSha = filesQ.data?.tip_sha;
  const review = reviewQ.data;
  const title = review?.title?.trim() || review?.head_ref || `Review #${id}`;
  const activePsNum = filesQ.data?.ps_number;

  // V80-M3 — entering the review diff auto-sets the browser-only "current
  // review" marker for this repo (no click needed), same as
  // `ReviewDetail.tsx`'s Room mount effect — `lib/currentReview.ts`; the
  // daemon has no notion of it.
  useEffect(() => {
    if (!idOk || !review) return;
    setCurrentReview(repo, { id: String(id), title });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [repo, id, idOk, review, title]);

  const [helpOpen, setHelpOpen] = useState(false);
  const [filesOpen, setFilesOpen] = useState(false);
  const [jump, setJump] = useState("");
  const fileRollup = useMemo(
    () => (commentsQ.data ? indexThreads(commentsQ.data).rollup.perFile : null),
    [commentsQ.data],
  );
  // V80-M1 — `?files=all`: the jump palette's candidates widen to the
  // whole tip tree too (this route's own copy of `useReviewAllFiles`;
  // TanStack Query shares the cache with `ReviewMapColumn`'s call under
  // the same key, so this is never a second fetch). Every extra path is a
  // synthetic, `status: ""` row — same "outside the diff" shape
  // `buildAllFilesTree` uses — so `jumpHits`' own `SpeedFilterHit<
  // ReviewFileRow>` type needs no widening.
  const allFilesQ = useReviewAllFiles(repo, tipSha, filesMode === "all");
  const jumpCandidates = useMemo(() => {
    if (filesMode !== "all") return ordered;
    const known = new Set(paths);
    const extra: ReviewFileRow[] = (allFilesQ.data?.paths ?? [])
      .filter((p) => !known.has(p))
      .map((p) => ({
        path: p,
        old_path: null,
        status: "",
        additions: 0,
        deletions: 0,
        blob_sha: "",
        viewed: false,
        viewed_stale: false,
        open_annotations: 0,
      }));
    return [...ordered, ...extra];
  }, [filesMode, ordered, paths, allFilesQ.data]);
  const jumpHits = useMemo(
    () =>
      speedFilterItems(jumpCandidates, jump, (f) => f.path + (f.old_path ? ` ${f.old_path}` : "")),
    [jumpCandidates, jump],
  );
  // V80-F1 — the SAME union tree `ReviewMapColumn` builds for the desktop
  // map column, computed here ONCE and shared with `ReviewDiffRail`'s
  // mobile drawer so "All files" reads identically in both homes rather
  // than each recomputing its own copy from the same `allFilesQ` data
  // (the hook call above is unaffected — TanStack Query dedupes the
  // identical `["review-all-files", repo, tipSha]` key regardless of how
  // many components ask for it).
  const allFilesUnion = useMemo(
    () => (filesMode === "all" ? buildAllFilesTree(ordered, allFilesQ.data?.paths ?? []) : null),
    [filesMode, ordered, allFilesQ.data],
  );

  async function toggleViewed(file: ReviewFileRow) {
    const wasViewed = !!(file.viewed && !file.viewed_stale);
    try {
      if (wasViewed) {
        await delViewed.mutateAsync(file.path);
      } else {
        await putViewed.mutateAsync({ path: file.path, blob_sha: file.blob_sha });
      }
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: wasViewed ? "markUnviewed" : "markViewed", kind: "file", id: file.path },
      );
      writeExpanded(next.expandedFiles, next.expandedHunks);
      setCourtesy((s) => reduceDeepLinkCourtesy(s, { type: "clear", id: file.path }));
      if (wasViewed) {
        setKeys((s) => {
          if (!s.collapsed.has(file.path)) return s;
          const collapsed = new Set(s.collapsed);
          collapsed.delete(file.path);
          return { ...s, collapsed };
        });
      }
    } catch (err) {
      toast.err(`couldn't update viewed: ${msg(err)}`);
    }
  }

  function goCockpit() {
    navigate(reviewUrl(repo, id));
  }

  function goFile(idx: number) {
    const path = paths[idx];
    if (!path) return;
    if (single) {
      openFileInCenter(path);
      return;
    }
    // All-files `]f`/`[f` move the cursor only. Writing `?file=` here is the
    // map-click contract (`openFileInCenter`); doing it on file motion made
    // the first-hunk scroll effect treat `]f` as a tree landing and broke
    // review-diff-v2.spec.ts's later hunk-viewed click.
    apply({ type: "gotoFile", fileIdx: idx });
  }

  /// V76-R2b — click/Enter on a tree file opens THAT file in the center
  /// (single-file focus) with `?file=` on the URL (Location Contract).
  /// V76-R4d.3 — the query is merged onto `window.location.search` AT CALL
  /// TIME (`mergeCurrentSearch`), never the render-time snapshot: a write
  /// issued while an earlier one is still in the router's deferred commit
  /// must not re-emit the old params and drop it.
  function openFileInCenter(path: string) {
    const idx = paths.indexOf(path);
    if (idx >= 0) apply({ type: "gotoFile", fileIdx: idx });
    navigate(
      reviewDiffHref(repo, id, path) +
        mergeCurrentSearch((p) => {
          p.set("file", path);
          // These named a place in the file being left.
          for (const key of ["finding", "thread", "line", "side"]) p.delete(key);
        }),
      { replace: true },
    );
  }

  /// V73-K2c (kbc-pseudo/1) — "the map column's chapter zero" opener. A
  /// pseudo path is never one of `paths`/`ordered` (it is not a diffed
  /// file at all), so this ALWAYS navigates to the path-segment route
  /// (which is what puts the page in single-file-focus mode,
  /// `single = focusPath.length > 0` above) rather than reusing `goFile`'s
  /// index-based lookup.
  function openPseudo(name: string) {
    navigate(
      reviewDiffHref(repo, id, pseudoPath(name)) +
        mergeCurrentSearch((p) => {
          for (const key of ["finding", "thread", "line", "side"]) p.delete(key);
        }),
    );
  }

  /// `] p` / `[ p` — step the HEAD patchset. A range keeps its base and
  /// moves its head, so stepping never silently collapses an interdiff
  /// into a plain patchset view.
  const stepPs = useCallback(
    (delta: 1 | -1) => {
      const list = (reviewQ.data?.patchsets ?? []).map((p) => p.ps_number).sort((a, b) => a - b);
      if (list.length === 0) return;
      const latest = list[list.length - 1];
      const curHead = psSel === null ? latest : typeof psSel === "number" ? psSel : psSel.to;
      const i = list.indexOf(curHead);
      const nextHead = list[(i === -1 ? list.length - 1 : i) + delta];
      if (nextHead === undefined) return;
      if (psRange) {
        if (psRange.from >= nextHead) return;
        setPs({ from: psRange.from, to: nextHead });
      } else {
        setPs(nextHead === latest ? null : nextHead);
      }
    },
    [reviewQ.data, psSel, psRange, setPs],
  );

  const toggleFold = useCallback((hid: string) => {
    setFolded((cur) => {
      const next = new Set(cur);
      if (next.has(hid)) next.delete(hid);
      else next.add(hid);
      return next;
    });
  }, []);
  const setFold = useCallback((hid: string, want: boolean) => {
    setFolded((cur) => {
      if (cur.has(hid) === want) return cur;
      const next = new Set(cur);
      if (want) next.add(hid);
      else next.delete(hid);
      return next;
    });
  }, []);

  const expandHunkBy = useCallback((hid: string, dir: "up" | "down") => {
    setExpandByHunk((cur) => {
      const prev = cur.get(hid) ?? { before: 0, after: 0 };
      const next = new Map(cur);
      next.set(
        hid,
        dir === "up"
          ? { before: prev.before + EXPAND_STEP, after: prev.after }
          : { before: prev.before, after: prev.after + EXPAND_STEP },
      );
      return next;
    });
  }, []);

  const toggleHunkViewed = useCallback(
    (path: string, hid: string) => {
      const viewed = hunkViewedSet.has(hid);
      void (async () => {
        try {
          if (viewed) await delHunkViewed.mutateAsync(hid);
          else await putHunkViewed.mutateAsync({ hunkId: hid, path });
          const next = reduceCollapseTick(
            { expandedFiles: new Set(expandedFiles), expandedHunks: new Set(expandedHunks) },
            { type: viewed ? "markUnviewed" : "markViewed", kind: "hunk", id: hid },
          );
          setExpanded([...next.expandedFiles], [...next.expandedHunks]);
          setCourtesy((s) => reduceDeepLinkCourtesy(s, { type: "clear", id: hid }));
          if (viewed) setFold(hid, false);
        } catch (err) {
          toast.err(`couldn't update hunk viewed: ${msg(err)}`);
        }
      })();
    },
    [hunkViewedSet, delHunkViewed, putHunkViewed, expandedFiles, expandedHunks, setExpanded, setFold],
  );

  const onToggleHunkSection = useCallback(
    (id: string, viewed: boolean, collapsed: boolean) => {
      const decision = toggleSectionCollapse({
        collapsed,
        viewed,
        expanded: expandedHunkSet.has(id),
      });
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "toggleSection", kind: "hunk", id, viewed, collapsed },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
      setFold(id, decision.userCollapsed);
    },
    [expandedFileSet, expandedHunkSet, setExpanded, setFold],
  );

  const onToggleFileSection = useCallback(
    (path: string, viewed: boolean, collapsed: boolean) => {
      const decision = toggleSectionCollapse({
        collapsed,
        viewed,
        expanded: expandedFileSet.has(path),
      });
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "toggleSection", kind: "file", id: path, viewed, collapsed },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
      setKeys((s) => {
        const has = s.collapsed.has(path);
        if (has === decision.userCollapsed) return s;
        const collapsedSet = new Set(s.collapsed);
        if (decision.userCollapsed) collapsedSet.add(path);
        else collapsedSet.delete(path);
        return { ...s, collapsed: collapsedSet };
      });
    },
    [expandedFileSet, expandedHunkSet, setExpanded],
  );

  // --- V73-K2a — drafts --------------------------------------------------
  const draftCreate = useCallback(
    async (
      path: string,
      side: DiffSide,
      line: number,
      lineEnd: number | undefined,
      body: string,
      intent: string,
    ) => {
      const draft: ReviewDraft = {
        id: newDraftId(),
        path,
        side,
        line,
        lineEnd,
        // The composer's own intent select offers the full annotation
        // vocabulary; a draft carries only the two the atomic batch can
        // publish, so anything else is recorded as a plain comment rather
        // than silently posted under a different intent.
        intent: intent === "question" ? "question" : "comment",
        body,
        createdAt: Date.now(),
      };
      setDrafts((cur) => upsertDraft(cur, draft));
      setDraftsOpen(true);
      toast.ok("Drafted — publish when the review is ready");
    },
    [],
  );

  const publishDrafts = useCallback(() => {
    if (drafts.drafts.length === 0 || publishing) return;
    void (async () => {
      setPublishing(true);
      try {
        // ONE request, ONE store transaction, at most ONE SSE. A refusal
        // writes nothing, so the tray is only cleared after a success.
        const psNumber =
          psSel === null ? null : typeof psSel === "number" ? psSel : psSel.to;
        const res = await postAnnotationsBatch(
          draftsToBatch(repo, id, psNumber, drafts.drafts),
        );
        setDrafts((cur) => clearDrafts(cur));
        setDraftsOpen(false);
        toast.ok(`Published ${res.applied} draft${res.applied === 1 ? "" : "s"}`);
        void queryClient.invalidateQueries({ queryKey: ["reviews", repo] });
      } catch (err) {
        toast.err(`publish failed — nothing was written: ${msg(err)}`);
      } finally {
        setPublishing(false);
      }
    })();
  }, [drafts, publishing, psSel, repo, id, queryClient]);

  const discardDrafts = useCallback(() => {
    if (drafts.drafts.length === 0) return;
    void (async () => {
      const ok = await confirm({
        title: "Discard every draft?",
        body: `${drafts.drafts.length} unpublished draft(s) will be deleted. This cannot be undone.`,
        confirmLabel: "Discard",
        danger: true,
      });
      if (!ok) return;
      setDrafts((cur) => clearDrafts(cur));
    })();
  }, [drafts, confirm]);

  const [focusThreadId, setFocusThreadId] = useState<string | null>(null);
  const seededFocus = useRef(false);
  useEffect(() => {
    if (seededFocus.current) return;
    if (threadId) {
      seededFocus.current = true;
      setFocusThreadId(threadId);
      return;
    }
    if (!findingParam) {
      seededFocus.current = true;
      return;
    }
    // Waiting on the findings fetch to resolve the slug -> annotation id;
    // `findingsQ.data` becoming available is the "resolved" signal (a miss
    // still marks seeded — nothing to focus, but never retries forever).
    if (findingsQ.data) {
      seededFocus.current = true;
      const f = findingsSlugMap.get(findingParam);
      if (f) setFocusThreadId(f.annotation_id);
      else toast.err("This finding is not part of the patchset shown here.");
    }
  }, [threadId, findingParam, findingsQ.data, findingsSlugMap]);

  // V76-R2c round 3 — a `?line=` / thread / inbound `?hunk=` / finding
  // deep-link is an INITIAL-NAVIGATION courtesy (implicit expand) for THAT
  // section so the flash target is mounted. Tick / un-tick of that section
  // clears the courtesy (`courtesy.cleared`); a fresh navigation (new
  // `deepLinkNavKey`) re-establishes it. The cursor's live `?hunk=` echo
  // is not a navigation — only `landedHunk` (first-render snapshot) is.
  const focusThreadPath = useMemo(() => {
    const want = focusThreadId ?? threadId;
    if (!want || !commentsQ.data) return null;
    for (const g of commentsQ.data.groups) {
      if (g.comments.some((c) => c.id === want)) return g.path;
    }
    return null;
  }, [focusThreadId, threadId, commentsQ.data]);
  const findingPath = useMemo(() => {
    if (!findingParam) return null;
    return findingsSlugMap.get(findingParam)?.location.path ?? null;
  }, [findingParam, findingsSlugMap]);
  // A link to a thread or a finding names no file, so the cursor follows once its file is known. A file the
  // diff does not list has no section in the stream: it opens on its own instead.
  const linkedPath = threadId ? focusThreadPath : findingPath;
  const seededLinked = useRef(false);
  useEffect(() => {
    if (seededLinked.current || single || !linkedPath || paths.length === 0) return;
    seededLinked.current = true;
    const fileIdx = paths.indexOf(linkedPath);
    if (fileIdx >= 0) apply({ type: "gotoFile", fileIdx });
    else {
      navigate(reviewDiffHref(repo, id, linkedPath) + mergeCurrentSearch(() => undefined), {
        replace: true,
      });
    }
  }, [single, linkedPath, paths, apply, navigate, repo, id]);
  /// The link names a place inside a file, so that place is where the page lands and no other rule scrolls.
  const linksToPlace = threadId !== null || findingParam !== null || line !== null;
  const deepLinkFile = useMemo(
    () =>
      deepLinkFileTarget({
        line,
        side,
        fileHint,
        focusPath,
        hunkParam: landedHunk,
        threadPath: focusThreadPath,
        findingPath,
      }),
    [line, side, fileHint, focusPath, landedHunk, focusThreadPath, findingPath],
  );
  const navKey = deepLinkNavKey({
    line,
    side,
    file: deepLinkFile,
    hunk: landedHunk,
    thread: threadId,
    finding: findingParam,
  });
  if (courtesy.key !== navKey) {
    setCourtesy({ key: navKey, cleared: new Set() });
  }
  const derivedExpandedFiles = useMemo(
    () =>
      new Set(
        withDeepLinkTarget(
          [...expandedFileSet],
          deepLinkFile && !courtesy.cleared.has(deepLinkFile) ? deepLinkFile : null,
        ),
      ),
    [expandedFileSet, deepLinkFile, courtesy],
  );
  const derivedExpandedHunks = useMemo(
    () =>
      new Set(
        withDeepLinkTarget(
          [...expandedHunkSet],
          landedHunk && !courtesy.cleared.has(landedHunk) ? landedHunk : null,
        ),
      ),
    [expandedHunkSet, landedHunk, courtesy],
  );

  function stepThread(dir: 1 | -1) {
    const next = stepThreadStop(threadStops, focusThreadId, dir);
    if (!next) return;
    setFocusThreadId(next.id);
    if (single && next.path !== focusPath) {
      goFile(next.fileIdx);
    } else if (!single && next.fileIdx !== keys.cursor.fileIdx) {
      apply({ type: "gotoFile", fileIdx: next.fileIdx });
    }
  }

  // PRR-F (design-ui.md §12.3) — guided tour. Reuses `goFile`/`apply`/
  // `setFocusThreadId`/`putViewed` verbatim (this unit's own brief: "REUSE
  // U3's key plumbing, do not fork it") — a tour stop is just a
  // (fileIdx, optional annotationId) pair driven through the SAME
  // machinery `n`/`p`/`t` already use.
  function goToTourStep(idx: number) {
    const stop = tourStops[idx];
    if (!stop) return;
    setTourStepIdx(idx);
    const fileIdx = paths.indexOf(stop.path);
    if (fileIdx >= 0) {
      if (single) goFile(fileIdx);
      else if (fileIdx !== keys.cursor.fileIdx) apply({ type: "gotoFile", fileIdx });
    }
    if (stop.annotationId) setFocusThreadId(stop.annotationId);
    // Auto-mark-viewed per file (design-ui.md §12.3: "auto-mark viewed per
    // file") — the existing PUT, never a new mutation.
    const row = ordered.find((f) => f.path === stop.path);
    if (row && !(row.viewed && !row.viewed_stale)) {
      void putViewed.mutateAsync({ path: row.path, blob_sha: row.blob_sha });
    }
  }
  function startTour() {
    setTourOnState(true);
    setTourParam(true);
    goToTourStep(0);
  }
  function exitTour() {
    setTourOnState(false);
    setTourParam(false);
  }
  function advanceTour(dir: 1 | -1) {
    const next = clampTourStep(tourStepIdx + dir, tourStops.length);
    if (next == null || next === tourStepIdx) return;
    goToTourStep(next);
  }

  const [dispositionMenuOpen, setDispositionMenuOpen] = useState(false);
  function openDispositionMenu() {
    if (!focusThreadId || !findingsById.has(focusThreadId)) return;
    setDispositionMenuOpen(true);
  }
  function closeDispositionMenu() {
    setDispositionMenuOpen(false);
  }
  async function applyDispositionFromMenu(d: FindingDisposition) {
    setDispositionMenuOpen(false);
    if (!focusThreadId) return;
    const f = findingsById.get(focusThreadId);
    if (!f) return;
    try {
      const active = f.disposition?.state === d;
      if (active) await dispositionMut.clearDisposition.mutateAsync(f.slug);
      else await dispositionMut.setDisposition.mutateAsync({ slug: f.slug, disposition: d });
      toast.ok(`${f.slug}: ${active ? "disposition cleared" : dispositionLabel(d)}`);
    } catch (err) {
      toast.err(`couldn't update disposition: ${msg(err)}`);
    }
  }

  async function copyFocusedFindingPermalink() {
    if (!focusThreadId) return;
    const f = findingsById.get(focusThreadId);
    if (!f) return;
    const href = reviewDiffHref(repo, id, f.location.path, { finding: f.slug });
    try {
      await navigator.clipboard.writeText(`${window.location.origin}${href}`);
      toast.ok("Finding permalink copied");
    } catch {
      toast.err("couldn't copy permalink");
    }
  }

  const cursorPath = keys.files[keys.cursor.fileIdx] ?? "";
  const cursorRow = ordered.find((f) => f.path === cursorPath);

  // --- V73-K2a — the cursor hunk, and `?hunk=`'s two directions ----------
  //
  // The hunk cursor is `keys.cursor.hunkIdx` (unchanged — `j`/`k` already
  // drove it). What is new is that it has a NAME on the wire: the hunk's
  // content address. `?hunk=` seeds the cursor once on landing, and every
  // cursor move writes it back, so a copied URL reopens the same CHANGE
  // even after a rebase renumbers the file.
  const cursorParsed = parsedByPath.get(cursorPath) ?? null;
  const cursorHunkId = useMemo(() => {
    const hunk = cursorParsed?.hunks[keys.cursor.hunkIdx];
    return hunk ? hunkId(cursorPath, hunk) : null;
  }, [cursorParsed, cursorPath, keys.cursor.hunkIdx]);

  const seededHunk = useRef(false);
  useEffect(() => {
    if (seededHunk.current || !hunkParam || parsedByPath.size === 0) return;
    if (linksToPlace) {
      // The landing picks the hunk that holds the linked place.
      seededHunk.current = true;
      return;
    }
    for (const [path, parsed] of parsedByPath) {
      const idx = parsed.hunks.findIndex((h) => hunkId(path, h) === hunkParam);
      if (idx === -1) continue;
      seededHunk.current = true;
      const fileIdx = paths.indexOf(path);
      if (fileIdx >= 0) {
        cursorMoved.current = true;
        setKeys((st) => {
          const at = reduceDiffKeys(st, { type: "gotoFile", fileIdx }, hunkCounts);
          return { ...at, cursor: { fileIdx, hunkIdx: idx } };
        });
      }
      return;
    }
  }, [hunkParam, parsedByPath, paths, hunkCounts, linksToPlace]);

  // Cursor → URL. Deliberately `replace`, like every other view writer on
  // this route: stepping hunks must not fill the history stack.
  const lastWrittenHunk = useRef<string | null>(null);
  useEffect(() => {
    if (!seededHunk.current && hunkParam) return;
    if (cursorHunkId === null || lastWrittenHunk.current === cursorHunkId) return;
    lastWrittenHunk.current = cursorHunkId;
    setParam("hunk", cursorHunkId);
  }, [cursorHunkId, hunkParam, setParam]);

  const mapOpen = mapParamOpen && !isMobile;
  // DK-CODEREV-B: the diff reserves the open drafts tray's measured height (desktop only).
  useDraftsHeight(draftsOpen, !isMobile);
  const chapters = useMemo(() => mapChapters(ordered, stops), [ordered, stops]);
  const findingsCountByPath = useMemo(() => {
    const m = new Map<string, number>();
    for (const f of findingsQ.data?.findings ?? []) {
      m.set(f.location.path, (m.get(f.location.path) ?? 0) + 1);
    }
    return m;
  }, [findingsQ.data]);
  const mapStateByPath = useMemo(() => {
    const m = new Map<string, MapRowState>();
    for (const f of ordered) {
      m.set(f.path, {
        path: f.path,
        viewed: f.viewed,
        viewedStale: f.viewed_stale,
        openComments: fileRollup?.get(f.path)?.open ?? f.open_annotations,
        findings: findingsCountByPath.get(f.path) ?? 0,
        drafts: draftsByPath.get(f.path) ?? 0,
        noise: (fileNoiseByPath.get(f.path) ?? []).map((l) => l.cls),
      });
    }
    return m;
  }, [ordered, fileRollup, findingsCountByPath, draftsByPath, fileNoiseByPath]);

  const onToggleTurns = useCallback((hunkId: string) => {
    setTurnsOpenId((cur) => (cur === hunkId ? null : hunkId));
  }, []);

  const v2: DiffV2Api = useMemo(
    () => ({
      ctx: ctxDial,
      noiseMode,
      movedIndex,
      fileNoise: [],
      hunkViewed: hunkViewedSet,
      expandedHunks: derivedExpandedHunks,
      deepLinkFile,
      deepLinkLine: line,
      deepLinkSide: side,
      deepLinkHunk: landedHunk,
      deepLinkCleared: courtesy.cleared,
      folded,
      expand: expandByHunk,
      drafts,
      currentHunk: null,
      onParsed,
      onToggleHunkViewed: toggleHunkViewed,
      onToggleFold: toggleFold,
      onToggleHunkSection,
      onExpandHunk: expandHunkBy,
      onDraftCreate: draftCreate,
      turnsOpenId,
      onToggleTurns,
    }),
    [
      ctxDial,
      noiseMode,
      movedIndex,
      hunkViewedSet,
      derivedExpandedHunks,
      deepLinkFile,
      line,
      side,
      landedHunk,
      courtesy,
      folded,
      expandByHunk,
      drafts,
      onParsed,
      toggleHunkViewed,
      toggleFold,
      onToggleHunkSection,
      expandHunkBy,
      draftCreate,
      turnsOpenId,
      onToggleTurns,
    ],
  );
  /// Per-file specialisation of `v2` — the file's own noise labels and
  /// whether the hunk cursor is inside it. One object per rendered file,
  /// built from the shared bag rather than a second derivation.
  const v2For = useCallback(
    (path: string): DiffV2Api => ({
      ...v2,
      fileNoise: fileNoiseByPath.get(path) ?? [],
      currentHunk: path === cursorPath ? keys.cursor.hunkIdx : null,
    }),
    [v2, fileNoiseByPath, cursorPath, keys.cursor.hunkIdx],
  );

  // Keep latest values for the window keydown handler without rebinding.
  const live = useRef({
    apply,
    keys,
    hunkCounts,
    ordered,
    paths,
    single,
    mode,
    helpOpen,
    cursorRow,
    goCockpit,
    goFile,
    setView,
    toggleViewed,
    setHelpOpen,
    overlay,
    setOverlay,
    stepThread,
    focusThreadId,
    dispositionMenuOpen,
    openDispositionMenu,
    closeDispositionMenu,
    applyDispositionFromMenu,
    copyFocusedFindingPermalink,
    tourOn,
    advanceTour,
    exitTour,
  });
  live.current = {
    apply,
    keys,
    hunkCounts,
    ordered,
    paths,
    single,
    mode,
    helpOpen,
    cursorRow,
    goCockpit,
    goFile,
    setView,
    toggleViewed,
    setHelpOpen,
    overlay,
    setOverlay,
    stepThread,
    focusThreadId,
    dispositionMenuOpen,
    openDispositionMenu,
    closeDispositionMenu,
    applyDispositionFromMenu,
    copyFocusedFindingPermalink,
    tourOn,
    advanceTour,
    exitTour,
  };

  // V70-A5 — the diff's keys, as kbc-cmd/1 handlers.
  //
  // `useCommandScope` publishes the live context so the palette, the `?`
  // sheet and which-key all know what is available RIGHT NOW; the handlers
  // below are the execution half (the two-layer rule: the registry declares,
  // the surface that renders the thing runs it).
  //
  // Two modal gates survive, and stay LOCAL because they are facts about this
  // component's own state: with the help sheet up, only its dismissal is
  // read; with the disposition menu open, only a/d/w/f and its dismissal are.
  // The registry expresses the second one as `when: diff.menu` / `!diff.menu`
  // so the palette and the conflicts gate see it too.
  /// The `c`/`C` compose action, lifted out of the old switch: find the
  /// cursor row's line number on the requested side and open the composer
  /// there. Unchanged behaviour — only its home moved.
  function composeAtCursor(want: DiffSide) {
    const L = live.current;
    const path = L.keys.files[L.keys.cursor.fileIdx];
    if (!path) return;
    const root = document.querySelector(`[data-kbc-rdiff-file="${cssAttr(path)}"]`);
    if (!root) return;
    const current = root.querySelector("[data-kbc-diff-current]") ?? root;
    const attr = want === "old" ? "data-old-line" : "data-new-line";
    const el = current.querySelector(`[${attr}]`) ?? root.querySelector(`[${attr}]`);
    const raw = el?.getAttribute(attr);
    const n = raw ? Number(raw) : NaN;
    if (!Number.isFinite(n) || n < 1) return;
    setComposeReq({ path, side: want, line: n, token: Date.now() });
  }

  useCommandScope("diff", {
    "diff.menu": dispositionMenuOpen,
    "diff.tour": tourOn,
    "help.open": helpOpen,
  });

  function gated(fn: () => void): () => void {
    return () => {
      const L = live.current;
      if (L.helpOpen || L.dispositionMenuOpen) return;
      fn();
    };
  }
  function nextFile(delta: 1 | -1) {
    const L = live.current;
    if (L.single) L.goFile(L.keys.cursor.fileIdx + delta);
    else L.apply({ type: delta === 1 ? "nextFile" : "prevFile" });
  }

  // The noise mode a toggle chord has asked for but the URL has not rendered
  // back yet; cleared whenever the rendered mode changes (see the effect).
  const pendingNoise = useRef<NoiseMode | null>(null);
  useEffect(() => {
    pendingNoise.current = null;
  }, [noiseMode]);

  useCommandHandlers({
    "diff.hunk-next": gated(() => live.current.apply({ type: "nextHunk" })),
    "diff.hunk-prev": gated(() => live.current.apply({ type: "prevHunk" })),
    "diff.file-next": gated(() => nextFile(1)),
    "diff.file-prev": gated(() => nextFile(-1)),
    "diff.file-first": gated(() => live.current.apply({ type: "firstFile" })),
    "diff.file-last": gated(() => live.current.apply({ type: "lastFile" })),
    "diff.toggle-viewed": gated(() => {
      const L = live.current;
      if (L.cursorRow) void L.toggleViewed(L.cursorRow);
    }),
    "diff.viewed-advance": gated(() => {
      const L = live.current;
      const row = L.cursorRow;
      if (!row) return;
      void (async () => {
        if (!(row.viewed && !row.viewed_stale)) await L.toggleViewed(row);
        const viewed = new Set(
          L.ordered.filter((f) => f.viewed && !f.viewed_stale).map((f) => f.path),
        );
        viewed.add(row.path);
        const next = nextUnviewedFileIdx(L.paths, viewed, L.keys.cursor.fileIdx);
        if (next != null) L.goFile(next);
      })();
    }),
    "diff.compose-new": gated(() => composeAtCursor("new")),
    "diff.compose-old": gated(() => composeAtCursor("old")),
    "diff.split-toggle": gated(() => {
      const L = live.current;
      L.setView(L.mode === "split" ? "unified" : "split");
    }),
    "diff.collapse": gated(() => {
      const L = live.current;
      const path = L.keys.files[L.keys.cursor.fileIdx];
      const row = L.cursorRow;
      if (!path || !row) return;
      const viewed = !!(row.viewed && !row.viewed_stale);
      const fc = fileCollapse({
        viewed,
        userCollapsed: L.keys.collapsed.has(path),
        expanded: expandedFileSet.has(path),
      });
      onToggleFileSection(path, viewed, fc.collapsed);
    }),
    "diff.thread-next": gated(() => live.current.stepThread(1)),
    "diff.thread-prev": gated(() => live.current.stepThread(-1)),
    "diff.overlay-cycle": gated(() => {
      const L = live.current;
      L.setOverlay(nextOverlayMode(L.overlay));
    }),
    "diff.disposition": gated(() => live.current.openDispositionMenu()),
    "diff.permalink-copy": gated(() => void live.current.copyFocusedFindingPermalink()),
    "diff.tour-next": gated(() => live.current.advanceTour(1)),
    "diff.tour-prev": gated(() => live.current.advanceTour(-1)),
    // --- V73-K2a — diff v2's twelve rows -------------------------------
    //
    // All `dispatch: "surface"`, all registered HERE, which is what keeps
    // `commands/deadRows.test.ts`'s ledger at zero and what
    // `web-code/CLAUDE.md`'s keyboard section asks a new row's author to
    // check before trusting the key does anything.
    "diff.hunk-viewed": gated(() => {
      if (cursorHunkId) toggleHunkViewed(cursorPath, cursorHunkId);
    }),
    "diff.fold": gated(() => {
      if (!cursorHunkId) return;
      setFold(cursorHunkId, true);
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "markViewed", kind: "hunk", id: cursorHunkId },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
    }),
    "diff.unfold": gated(() => {
      if (!cursorHunkId) return;
      setFold(cursorHunkId, false);
      if (!hunkViewedSet.has(cursorHunkId)) return;
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "toggleSection", kind: "hunk", id: cursorHunkId, viewed: true, collapsed: true },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
    }),
    "diff.fold-toggle": gated(() => {
      if (!cursorHunkId) return;
      const viewed = hunkViewedSet.has(cursorHunkId);
      const c = hunkCollapse({
        viewed,
        folded: folded.has(cursorHunkId),
        byNoise: false,
        expanded: expandedHunkSet.has(cursorHunkId),
      });
      onToggleHunkSection(cursorHunkId, viewed, c.collapsed);
    }),
    "diff.section-toggle": gated(() => {
      if (cursorHunkId) {
        const viewed = hunkViewedSet.has(cursorHunkId);
        const c = hunkCollapse({
          viewed,
          folded: folded.has(cursorHunkId),
          byNoise: false,
          expanded: expandedHunkSet.has(cursorHunkId),
        });
        onToggleHunkSection(cursorHunkId, viewed, c.collapsed);
        return;
      }
      const path = cursorPath;
      const row = cursorRow;
      if (!path || !row) return;
      const viewed = !!(row.viewed && !row.viewed_stale);
      const fc = fileCollapse({
        viewed,
        userCollapsed: keys.collapsed.has(path),
        expanded: expandedFileSet.has(path),
      });
      onToggleFileSection(path, viewed, fc.collapsed);
    }),
    "diff.collapse-viewed": gated(() => {
      const fileIds = ordered.filter((f) => f.viewed && !f.viewed_stale).map((f) => f.path);
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "collapseAllViewed", fileIds, hunkIds: [...hunkViewedSet] },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
    }),
    "diff.expand-all": gated(() => {
      const hunkIds: string[] = [];
      for (const [p, parsed] of parsedByPath) {
        for (const h of parsed.hunks) hunkIds.push(hunkId(p, h));
      }
      const next = reduceCollapseTick(
        { expandedFiles: expandedFileSet, expandedHunks: expandedHunkSet },
        { type: "expandAll", fileIds: paths, hunkIds },
      );
      setExpanded([...next.expandedFiles], [...next.expandedHunks]);
      setKeys((s) => (s.collapsed.size === 0 ? s : { ...s, collapsed: new Set() }));
      setFolded(new Set());
    }),
    "diff.context-cycle": gated(() => setCtx(nextDiffCtx(ctxDial))),
    "diff.noise-toggle": gated(() => {
      // Flip the LATEST requested mode: a second chord can arrive before the
      // first one's URL write has rendered back, and `noiseMode` in this
      // closure is then stale (the lost second `Space n`).
      const next = nextNoiseMode(noiseMode, pendingNoise.current);
      pendingNoise.current = next;
      setNoiseMode(next);
    }),
    "diff.map-toggle": gated(() => setMapOpen(!mapParamOpen)),
    // V80-M1 — the tree mode toggle ("Changed (N) | All files").
    "diff.tree-mode-toggle": gated(() =>
      setFilesMode(filesMode === "all" ? "changed" : "all"),
    ),
    "diff.tree-focus": gated(() => treeHandle.current?.focus()),
    "diff.tree-toggle-folder": gated(() => treeHandle.current?.toggleFocusedFolder()),
    "diff.tree-collapse-all": gated(() => treeHandle.current?.collapseAllFolders()),
    "diff.map-reset": gated(() => splitHandle.current?.resetWidth()),
    "diff.ps-next": gated(() => stepPs(1)),
    "diff.ps-prev": gated(() => stepPs(-1)),
    "diff.drafts": gated(() => setDraftsOpen((v) => !v)),
    "diff.publish": gated(() => publishDrafts()),
    "diff.drafts-discard": gated(() => discardDrafts()),
    // V73-K2c — kbc-hunk-turns/1, the on-demand loopback join for the
    // CURSOR hunk (the same `cursorHunkId` the `Space h`/`z c` family
    // already act on).
    "diff.hunk-turns": gated(() => {
      if (cursorHunkId) onToggleTurns(cursorHunkId);
    }),
    // V73-K2c — kbc-pseudo/1, chapter zero. Four fixed rows rather than a
    // `Space {1-9}`-style wildcard (`drawer.tab`'s own precedent): these
    // name four SPECIFIC, permanent files, not an open-ended list, so a
    // dedicated id per file is the honest shape.
    "diff.pseudo.pr-body": gated(() => openPseudo("pr-body.md")),
    "diff.pseudo.review-md": gated(() => openPseudo("review.md")),
    "diff.pseudo.findings": gated(() => openPseudo("findings.json")),
    "diff.pseudo.commits": gated(() => openPseudo("commits.md")),
    // The four menu picks are `when: diff.menu` rows, so they only resolve
    // while the menu is up — no local gate needed, and no swallow: any other
    // key is blocked by `gated` above rather than by a blanket preventDefault.
    "diff.disposition.agree": () => void live.current.applyDispositionFromMenu("agree"),
    "diff.disposition.dispute": () => void live.current.applyDispositionFromMenu("dispute"),
    "diff.disposition.waive": () => void live.current.applyDispositionFromMenu("waive"),
    "diff.disposition.fix-later": () => void live.current.applyDispositionFromMenu("fix-later"),
    // The Esc class. Innermost first, and NEVER navigation: the old
    // `Escape → goCockpit()` third branch is gone — leaving the page is `u`
    // (`nav.back`) or the browser's own Back, both of which restore the
    // scroll position Esc used to throw away.
    "dismiss.help": () => live.current.setHelpOpen(false),
    "dismiss.menu": () => live.current.closeDispositionMenu(),
    "dismiss.mode": () => {
      const L = live.current;
      if (L.tourOn) L.exitTour();
    },
    "help.keys": () => live.current.setHelpOpen(!live.current.helpOpen),
  });

  // Cursor row: mark, and scroll only when the cursor moved (`showCursor`). This runs again for every file
  // body that loads. Collapsed / unfetched files mark the section header.
  useEffect(() => {
    const path = keys.files[keys.cursor.fileIdx];
    if (!path) return;
    const root = document.querySelector(`[data-kbc-rdiff-file="${cssAttr(path)}"]`);
    if (!root) return;
    document.querySelectorAll("[data-kbc-diff-current]").forEach((el) => {
      el.removeAttribute("data-kbc-diff-current");
    });
    const hunks = root.querySelectorAll(".kbc-diff__hunk, .kbc-sdiff__hunk");
    const header = root.querySelector("[data-kbc-rdiff-section]");
    const hunk = hunks[keys.cursor.hunkIdx] as HTMLElement | undefined;
    const target = hunk ?? (header as HTMLElement | null) ?? (root as HTMLElement);
    target.setAttribute("data-kbc-diff-current", "");
    const next: ShownCursor = {
      at: cursorAt(mode, path, keys.cursor.hunkIdx),
      part: hunk ? "hunk" : "head",
      acts: readerActs.current,
    };
    const { scroll, shown } = showCursor(shownCursor.current, next, cursorMoved.current);
    shownCursor.current = shown;
    if (scroll) target.scrollIntoView({ block: "nearest" });
  }, [keys.cursor.fileIdx, keys.cursor.hunkIdx, keys.files, hunkCounts, mode, keys.collapsed, loading]);

  // `?thread=`/`?finding=` deep-link + PRR-U3's `t`/`T` stepping: scroll to
  // the focused thread (or its resolved line), expand it (DiffThread
  // watches flashThreadId), flash. Generalized from the pre-PRR-U3
  // one-shot "flash the URL's ?thread= once" effect to re-fire on every
  // `focusThreadId` CHANGE (guarded by `lastFlashed` so it never re-flashes
  // the SAME id twice) — `t`/`T` repeatedly change `focusThreadId`, so this
  // is the same machinery, just no longer single-shot.
  //
  // V80-R4 (carry-over from M1) — a path OUTSIDE the diff (or with zero
  // real hunks) renders its thread rows from a WHOLE-FILE body, which
  // needs `FileDiffBody`'s own `GET /api/file` fetch to land before
  // `[data-kbc-review-thread]` exists at all — the SAME race the `?line=`
  // effect below already had to handle (M1 gave THAT one a bounded
  // retry; this one still bailed on the first miss). Retry a BOUNDED
  // number of times instead of silently giving up on the flash (root
  // CLAUDE.md #31's "bounded per-frame retry" posture). A section that
  // exists but is COLLAPSED is a different, already-handled case — it is
  // not retried here; `derivedExpandedFiles` is already a dep, so
  // expanding the section re-runs this effect and finds it un-collapsed.
  const lastFlashed = useRef<string | null>(null);
  useEffect(() => {
    if (!focusThreadId || lastFlashed.current === focusThreadId) return;
    const tid = focusThreadId;
    const actsBefore = readerActs.current;
    let cancelled = false;
    let retryTimer: number | undefined;
    const find = () =>
      document.querySelector<HTMLElement>(`[data-kbc-review-thread="${cssAttr(tid)}"]`);

    function attempt(remaining: number) {
      if (cancelled || lastFlashed.current === tid) return;
      const el = find();
      if (!el) {
        if (remaining > 0) {
          retryTimer = window.setTimeout(() => attempt(remaining - 1), 150);
        } else if (focusThreadPath && readerActs.current === actsBefore) {
          // The thread is not drawn here, for example because its kind is hidden. Its file is the next best.
          document
            .querySelector(`[data-kbc-rdiff-file="${cssAttr(focusThreadPath)}"]`)
            ?.scrollIntoView({ block: "start" });
        }
        return;
      }
      const section = el.closest("[data-kbc-rdiff-file]");
      if (section?.getAttribute("data-kbc-rdiff-collapsed") === "1") return;
      lastFlashed.current = tid;
      flash(el);
      // The top of a long thread says what it is about; its middle does not.
      landOn(find, el.offsetHeight > window.innerHeight / 2 ? "start" : "center");
    }
    attempt(LAND_TRIES);

    return () => {
      cancelled = true;
      window.clearTimeout(retryTimer);
    };
  }, [
    focusThreadId,
    focusThreadPath,
    focusPath,
    commentsQ.data,
    hunkCounts,
    mode,
    derivedExpandedFiles,
    landOn,
    loading,
  ]);

  // `?line=N&side=` deep-link: scroll + flash. Works in both unified and split
  // (rows carry data-old-line / data-new-line).
  //
  // V80-M1 — a path OUTSIDE the diff (or a known one with no textual
  // hunks) renders its rows from a WHOLE-FILE body, which needs
  // `FileDiffBody`'s own `GET /api/file` fetch to land before `[data-*-
  // line]` exists at all — a beat after this effect's own deps settle,
  // and none of them change once that fetch resolves (it lives entirely
  // inside `FileDiffBody`'s local state). A single synchronous check would
  // silently miss the flash for exactly that case. Retry a BOUNDED number
  // of times instead — never a standing loop (root CLAUDE.md #31's own
  // "bounded per-frame retry" posture) — rather than trade one miss for
  // another.
  const flashed = useRef(false);
  useEffect(() => {
    if (flashed.current || line == null || side == null) return;
    const path = focusPath || fileHint || paths[keys.cursor.fileIdx];
    if (!path) return;
    const attr = side === "old" ? "data-old-line" : "data-new-line";
    let cancelled = false;
    let retryTimer: number | undefined;
    const find = () => {
      const root = document.querySelector(`[data-kbc-rdiff-file="${cssAttr(path)}"]`);
      return root && root.getAttribute("data-kbc-rdiff-collapsed") !== "1"
        ? root.querySelector<HTMLElement>(`[${attr}="${line}"]`)
        : null;
    };

    function attempt(remaining: number) {
      if (cancelled || flashed.current) return;
      const row = find();
      if (row) {
        flashed.current = true;
        flash(row);
        landOn(find, "center");
        return;
      }
      if (remaining > 0) {
        retryTimer = window.setTimeout(() => attempt(remaining - 1), 150);
      }
    }
    // A row that is already drawn flashes on this first, synchronous call.
    attempt(LAND_TRIES);

    return () => {
      cancelled = true;
      window.clearTimeout(retryTimer);
    };
  }, [
    line,
    side,
    focusPath,
    fileHint,
    paths,
    keys.cursor.fileIdx,
    hunkCounts,
    mode,
    derivedExpandedFiles,
    derivedExpandedHunks,
    landOn,
    loading,
  ]);

  // `?file=` all-files scroll hint (once the section exists).
  const fileScrolled = useRef(false);
  useEffect(() => {
    if (fileScrolled.current || single || !fileHint) return;
    const find = () =>
      document.querySelector<HTMLElement>(`[data-kbc-rdiff-file="${cssAttr(fileHint)}"]`);
    if (!find()) return;
    fileScrolled.current = true;
    if (!linksToPlace) landOn(find, "start");
  }, [fileHint, single, paths, linksToPlace, landOn, loading]);

  // V76-R2b — after a tree click lands in SINGLE-file focus, put the
  // FIRST hunk in view. All-files `?file=` keeps the older section-scroll
  // above — it must not steal the first hunk of file 0, which
  // review-diff-v2.spec.ts clicks.
  const openedOn = useRef(focusPath);
  const hunkScrolledFor = useRef<string | null>(null);
  useEffect(() => {
    const path = focusPath;
    if (!path) return;
    if (hunkScrolledFor.current === path) return;
    const root = document.querySelector(`[data-kbc-rdiff-file="${cssAttr(path)}"]`);
    if (!root) return;
    const hunk =
      root.querySelector("[data-kbc-hunk]") ??
      root.querySelector("[data-kbc-sdiff-row='hunk']") ??
      root.querySelector(".kbc-diff__hunk");
    if (!hunk) return;
    hunkScrolledFor.current = path;
    // The link that opened this file may name a line or a thread in it. That is where the page lands.
    if (!(linksToPlace && path === openedOn.current)) hunk.scrollIntoView({ block: "start" });
    if (root instanceof HTMLElement) {
      if (!root.hasAttribute("tabindex")) root.tabIndex = -1;
      root.focus({ preventScroll: true });
    }
  }, [focusPath, hunkCounts, mode, paths, linksToPlace, loading]);

  const roomLink = { label: "Open the review", href: reviewUrl(repo, id), key: "room" };
  if (!idOk) {
    return (
      <main id="main">
        <StateCard kind="empty" title="No such review" reason="The number in this link is not a review number." />
      </main>
    );
  }
  if (loading) {
    return <DiffPageSkeleton backHref={reviewUrl(repo, id)} title={review ? title : null} />;
  }
  const failed = (reviewQ.error ?? filesQ.error) as Error | null;
  if (failed || !review) {
    return (
      <main id="main">
        <StateCard
          kind="degraded"
          title="This review did not load"
          reason={failed?.message ?? "Review not found"}
          actions={[
            {
              label: "Try again",
              key: "retry",
              onClick: () => {
                void reviewQ.refetch();
                void filesQ.refetch();
              },
            },
            roomLink,
          ]}
          renderLink={(href, children) => <Link to={href}>{children}</Link>}
        />
      </main>
    );
  }
  if (!baseSha || !tipSha) {
    return (
      <main id="main">
        <StateCard
          kind="empty"
          title="Nothing to compare yet"
          reason="This review has no captured patchset."
          actions={[roomLink]}
          renderLink={(href, children) => <Link to={href}>{children}</Link>}
        />
      </main>
    );
  }

  const cursorIdx = keys.cursor.fileIdx;
  const hasPrev = cursorIdx > 0;
  const hasNext = cursorIdx < paths.length - 1;
  // PRR-U3 — the flash target is now `focusThreadId` (seeded from
  // `?thread=`/`?finding=`, then driven by `t`/`T`), not the raw URL param.
  const flashThreadId = focusThreadId;
  const composeFor = (path: string) =>
    composeReq && composeReq.path === path
      ? { side: composeReq.side, line: composeReq.line, token: composeReq.token }
      : null;

  return (
    <main
      ref={rootRef}
      className={
        "kbc-rdiff" +
        (single ? " kbc-rdiff--single" : " kbc-rdiff--all") +
        (draftsOpen ? " kbc-rdiff--drafts-open" : "")
      }
      id="main"
      data-kbc-rdiff={id}
      data-kbc-rdiff-mode={single ? "single" : "all"}
      data-kbc-rdiff-thread={threadId ?? undefined}
    >
      <ReviewDiffToolbar
        repo={repo}
        id={id}
        title={title}
        patchsets={review?.patchsets ?? []}
        psSel={psSel}
        psRange={psRange}
        since={sinceQ.data}
        authorOnly={authorOnly}
        onSetAuthorOnly={setAuthorOnly}
        psQuery={psQuery}
        activePsNum={activePsNum}
        onSetPs={setPs}
        viewedCount={viewedCount}
        filesCount={filesCount}
        pct={pct}
        mode={mode}
        onSetView={setView}
        overlay={overlay}
        onSetOverlay={setOverlay}
        ctxDial={ctxDial}
        onSetCtx={setCtx}
        noiseMode={noiseMode}
        onSetNoiseMode={setNoiseMode}
        noiseStats={noiseStats}
        isMobile={isMobile}
        mapOpen={mapOpen}
        mapParamOpen={mapParamOpen}
        onSetMapOpen={setMapOpen}
        draftsOpen={draftsOpen}
        onSetDraftsOpen={setDraftsOpen}
        drafts={drafts}
        tourOn={tourOn}
        tourStops={tourStops}
        tourStepIdx={tourStepIdx}
        onStartTour={startTour}
        onExitTour={exitTour}
        hasPrev={hasPrev}
        hasNext={hasNext}
        cursorIdx={cursorIdx}
        onGoFile={goFile}
        filesOpen={filesOpen}
        onSetFilesOpen={setFilesOpen}
        jump={jump}
        onSetJump={setJump}
        jumpHits={jumpHits}
        paths={paths}
        onSetHelpOpen={setHelpOpen}
        onPickFile={openFileInCenter}
        filesMode={filesMode}
        onSetFilesMode={setFilesMode}
      />
      <ReviewDiffCenter
        repo={repo}
        id={id}
        psQuery={psQuery}
        baseSha={baseSha}
        tipSha={tipSha}
        mode={mode}
        single={single}
        focusPath={focusPath}
        ordered={ordered}
        paths={paths}
        keys={keys}
        cursorPath={cursorPath}
        cursorIdx={cursorIdx}
        hasPrev={hasPrev}
        hasNext={hasNext}
        mapOpen={mapOpen}
        chapters={chapters}
        mapStateByPath={mapStateByPath}
        filesCount={filesCount}
        viewedCount={viewedCount}
        stops={stops}
        overlay={overlay}
        flashThreadId={flashThreadId}
        githubThreads={reviewGithubThreadsQ.data?.threads}
        psNumber={activePsNum ?? null}
        onHunks={onHunks}
        onGoFile={goFile}
        onSetMapOpen={setMapOpen}
        onSetParam={setParam}
        onToggleViewed={toggleViewed}
        onToggleFileSection={onToggleFileSection}
        expandedFiles={derivedExpandedFiles}
        eagerPath={deepLinkFile}
        composeFor={composeFor}
        v2For={v2For}
        withQuery={withQuery}
        reviewDiffHref={reviewDiffHref}
        pseudoFiles={pseudoQ.data?.files ?? []}
        onPickPseudo={openPseudo}
        treeRef={treeHandle}
        splitRef={splitHandle}
        onOpenFile={openFileInCenter}
        filesMode={filesMode}
        outsideDiffFiles={outsideDiffFiles}
      />
      <ReviewDiffRail
        filesOpen={filesOpen}
        onSetFilesOpen={setFilesOpen}
        ordered={ordered}
        cursorPath={cursorPath}
        stateByPath={mapStateByPath}
        onGoFile={goFile}
        onOpenFile={openFileInCenter}
        dispositionMenuOpen={dispositionMenuOpen}
        focusThreadId={focusThreadId}
        findingsById={findingsById}
        onCloseDispositionMenu={closeDispositionMenu}
        draftsOpen={draftsOpen}
        drafts={drafts}
        publishing={publishing}
        paths={paths}
        onSetDraftsOpen={setDraftsOpen}
        onSetDrafts={setDrafts}
        removeDraft={removeDraft}
        onPublishDrafts={publishDrafts}
        onDiscardDrafts={discardDrafts}
        helpOpen={helpOpen}
        onSetHelpOpen={setHelpOpen}
        filesMode={filesMode}
        onSetFilesMode={setFilesMode}
        outsideDiffFiles={outsideDiffFiles}
        allTree={allFilesUnion?.tree}
        changedPaths={allFilesUnion?.changedPaths}
      />
    </main>
  );
}
