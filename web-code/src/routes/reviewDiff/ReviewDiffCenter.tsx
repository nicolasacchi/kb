// `ReviewDiff`'s CENTER — the map column and the file stream (V73-K2b; the
// JSX moved out of `routes/ReviewDiff.tsx` verbatim, no behaviour change).
//
// Two layouts, one component, because they are ONE region: `single` renders
// the focused file plus its prev/next footer, `all` renders the lazy section
// per file. Everything it shows was computed by the route shell — the file
// order, the map row states, the per-file `DiffV2Api`. Re-deriving any of
// them here is what the kbc-tree/1 "renders rows it did NOT compute" rule
// forbids, in this route's shape.
import type { MutableRefObject } from "react";
import type { GithubThread, PseudoFile, ReviewFileRow } from "../../api/types";
import FileHeaderLegend from "../../components/diff/FileHeaderLegend";
import { Icon } from "../../components/iconSet";
import ReviewMapColumn, { type OutsideDiffFile } from "../../components/reviews/ReviewMapColumn";
import ReviewMapSplit, { type ReviewMapSplitHandle } from "../../components/reviews/ReviewMapSplit";
import type { ReviewFileTreeHandle } from "../../components/reviews/ReviewFileTree";
import PseudoFileView from "../../components/reviews/PseudoFileView";
import { fileCollapse } from "../../lib/collapseOnTick";
import { type DiffKeysState } from "../../lib/diffKeys";
import type { MapChapter, MapRowState } from "../../lib/reviewMapColumn";
import type { OverlayMode } from "../../lib/diffFindings";
import { StateCard } from "@kb/ui/StateCard";
import { pseudoNameFromPath } from "../../lib/pseudoFiles";
import type { DiffSide } from "../../lib/reviewComments";
import type { DiffMode } from "../../lib/prefs";
import { FileDiffBody, LazyDiffSection, roomRows, type DiffV2Api } from "./DiffSections";
import { useIsMobile } from "../../hooks/useIsMobile";
import { PhoneHeadMore, PhonePath } from "./phoneHead";
import { cssAttr } from "./helpers";

export interface ReviewDiffCenterProps {
  repo: string;
  id: number;
  psQuery: string;
  baseSha: string;
  tipSha: string;
  mode: DiffMode;
  single: boolean;
  focusPath: string;
  ordered: ReviewFileRow[];
  paths: string[];
  keys: DiffKeysState;
  cursorPath: string;
  cursorIdx: number;
  hasPrev: boolean;
  hasNext: boolean;
  mapOpen: boolean;
  chapters: MapChapter[];
  mapStateByPath: Map<string, MapRowState>;
  filesCount: number;
  viewedCount: number;
  stops: { path: string }[] | null;
  overlay: OverlayMode;
  flashThreadId: string | null;
  githubThreads: GithubThread[] | undefined;
  /// V80-M1 — the resolved patchset number (never `"latest"`), threaded
  /// down to every `FileDiffBody` for the whole-file caption's "at ps N"
  /// clause. `null`/absent degrades the caption honestly.
  psNumber?: number | null;
  onHunks: (path: string, n: number) => void;
  onGoFile: (idx: number) => void;
  onSetMapOpen: (next: boolean) => void;
  onSetParam: (key: string, value: string | null) => void;
  onToggleViewed: (file: ReviewFileRow) => Promise<void>;
  onToggleFileSection: (path: string, viewed: boolean, collapsed: boolean) => void;
  expandedFiles: ReadonlySet<string>;
  /// Deep-link target file — its body mounts eagerly so the flash row exists.
  eagerPath?: string | null;
  composeFor: (path: string) => { side: DiffSide; line: number; token?: number } | null;
  v2For: (path: string) => DiffV2Api;
  withQuery: (href: string) => string;
  reviewDiffHref: (repo: string, id: number, file?: string) => string;
  /// V73-K2c (kbc-pseudo/1) — the map column's chapter zero rows.
  pseudoFiles: PseudoFile[];
  onPickPseudo: (name: string) => void;
  treeRef?: MutableRefObject<ReviewFileTreeHandle | null>;
  splitRef?: MutableRefObject<ReviewMapSplitHandle | null>;
  /// Navigate to single-file focus. Map click uses this so the center
  /// actually opens THAT file (V76-R2b); `]f`/`[f` keep using `onGoFile`.
  onOpenFile?: (path: string) => void;
  /// V80-M1 — "Changed (N) | All files", threaded to the map column so it
  /// renders the right tree. The TOGGLE itself lives in the toolbar's View
  /// cluster (V80-R4) — this component only reads the mode, never writes it.
  filesMode: "changed" | "all";
  outsideDiffFiles?: readonly OutsideDiffFile[];
}

export default function ReviewDiffCenter({
  repo,
  id,
  psQuery,
  baseSha,
  tipSha,
  mode,
  single,
  focusPath,
  ordered,
  paths,
  keys,
  cursorPath,
  cursorIdx,
  hasPrev,
  hasNext,
  mapOpen,
  chapters,
  mapStateByPath,
  filesCount,
  viewedCount,
  stops,
  overlay,
  flashThreadId,
  githubThreads,
  psNumber,
  onHunks: onHunks,
  onGoFile: goFile,
  onSetMapOpen: setMapOpen,
  onSetParam: setParam,
  onToggleViewed: toggleViewed,
  onToggleFileSection,
  expandedFiles,
  eagerPath,
  composeFor,
  v2For,
  withQuery,
  reviewDiffHref,
  pseudoFiles,
  onPickPseudo,
  treeRef,
  splitRef,
  onOpenFile,
  filesMode,
  outsideDiffFiles,
}: ReviewDiffCenterProps) {
  const isMobile = useIsMobile();
  const pseudoName = pseudoNameFromPath(focusPath);

  function pickFile(path: string) {
    if (onOpenFile) {
      onOpenFile(path);
      return;
    }
    const idx = paths.indexOf(path);
    if (idx >= 0) goFile(idx);
    document
      .querySelector(`[data-kbc-rdiff-file="${cssAttr(path)}"]`)
      ?.scrollIntoView({ block: "start" });
    setParam("file", path);
  }

  const mapColumn = mapOpen ? (
    <ReviewMapColumn
      chapters={chapters}
      stateByPath={mapStateByPath}
      currentPath={cursorPath}
      fileCount={filesCount}
      viewedCount={viewedCount}
      derived={stops !== null && stops.length > 0}
      pseudoFiles={pseudoFiles}
      onPickPseudo={onPickPseudo}
      onPick={pickFile}
      onClose={() => setMapOpen(false)}
      treeRef={treeRef}
      repo={repo}
      tipSha={tipSha}
      filesMode={filesMode}
      outsideDiffFiles={outsideDiffFiles}
    />
  ) : null;

  const stream = (
        <div className="kbc-rdiff__stream">
        {/* V73-K2c (kbc-pseudo/1) — a pseudo path is never one of `ordered`
            (it is not a diffed file at all), so it is checked BEFORE the
            normal single/all branches below, in EITHER mode: navigating to
            one always puts the page in single-file focus
            (`openPseudo`/`focusPath.length > 0`), but this guard keeps the
            branch honest even if that invariant ever loosens. */}
        {pseudoName ? (
          <PseudoFileView repo={repo} reviewId={id} name={pseudoName} ps={psQuery} />
        ) : ordered.length === 0 && !single ? (
          // V80-M1 — an EMPTY patchset (zero changed files) still must not
          // block a single-file deep link to a path outside the diff: that
          // link depends on `single`/`focusPath`, never on `ordered`.
          <StateCard
            kind="empty"
            title="No files changed"
            reason="This patchset changes nothing. Pick another patchset in the toolbar."
          />
        ) : single ? (
          <>
            {(() => {
              // V80-M1 — `knownRow` is `undefined` for a path outside the
              // diff (the "All files" tree, or a deep link the diff never
              // touched); the synthetic fallback's `status: ""` says so
              // honestly rather than guessing "M" — `FileDiffBody`'s
              // `fileStatus` prop below reads the REAL row, never this one.
              const knownRow = ordered.find((f) => f.path === focusPath);
              const file = knownRow ?? {
                path: focusPath,
                old_path: null,
                status: "",
                additions: 0,
                deletions: 0,
                blob_sha: "",
                viewed: false,
                viewed_stale: false,
                open_annotations: 0,
              };
              const checked = !!(file.viewed && !file.viewed_stale);
              return (
                <section
                  className="kbc-rdiff__section kbc-rdiff__section--single"
                  data-kbc-rdiff-file={file.path}
                >
                  <header className="kbc-rdiff__section-head" data-kbc-rdiff-section={file.path}>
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
                    {file.blob_sha && (
                      <span className="kbc-rdiff__file-cues kbc-rdiff__file-cues--viewed">
                        <label
                          className={
                            "kbc-review__file-viewed" +
                            (isMobile ? "" : " kbc-rdiff__viewed" + (checked ? " is-checked" : ""))
                          }
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            onChange={() => void toggleViewed(file)}
                            aria-label={checked ? "mark unviewed" : "mark viewed"}
                            data-kbc-review-viewed={file.path}
                          />
                          {!isMobile && (
                            <Icon.Eye className="kbc-rdiff__viewed-glyph" aria-hidden="true" />
                          )}
                        </label>
                      </span>
                    )}
                    {isMobile ? <PhoneHeadMore path={file.path} /> : <FileHeaderLegend />}
                  </header>
                  <FileDiffBody
                    repo={repo}
                    reviewId={id}
                    ps={psQuery}
                    path={file.path}
                    from={baseSha}
                    to={tipSha}
                    mode={mode}
                    onHunks={onHunks}
                    compose={composeFor(file.path)}
                    flashThreadId={flashThreadId}
                    overlay={overlay}
                    githubThreads={githubThreads}
                    v2={v2For(file.path)}
                    fileStatus={knownRow?.status ?? null}
                    psNumber={psNumber}
                    // A file outside the diff has no counts to go by: about a screen of it.
                    room={knownRow ? roomRows(knownRow, v2For(file.path).ctx, isMobile) : 30}
                  />
                </section>
              );
            })()}
            <footer className="kbc-rdiff__footer" data-kbc-rdiff-footer>
              <button
                type="button"
                className="kbc-review__action"
                disabled={!hasPrev}
                onClick={() => goFile(cursorIdx - 1)}
                data-kbc-rdiff-footer-prev
              >
                {!isMobile && <Icon.Chevron className="kbc-rdiff__chevron--prev" aria-hidden="true" />}
                Prev file
              </button>
              <span className="kbc-rdiff__footer-pos">
                {cursorIdx + 1} / {paths.length}
              </span>
              <button
                type="button"
                className="kbc-review__action"
                disabled={!hasNext}
                onClick={() => goFile(cursorIdx + 1)}
                data-kbc-rdiff-footer-next
              >
                Next file
                {!isMobile && <Icon.Chevron aria-hidden="true" />}
              </button>
            </footer>
          </>
        ) : (
          ordered.map((file) => {
            const viewed = !!(file.viewed && !file.viewed_stale);
            const fc = fileCollapse({
              viewed,
              userCollapsed: keys.collapsed.has(file.path),
              expanded: expandedFiles.has(file.path),
            });
            return (
            <LazyDiffSection
              key={file.path}
              isMobile={isMobile}
              repo={repo}
              reviewId={id}
              ps={psQuery}
              file={file}
              from={baseSha}
              to={tipSha}
              mode={mode}
              compose={composeFor(file.path)}
              flashThreadId={flashThreadId}
              overlay={overlay}
              githubThreads={githubThreads}
              collapsed={fc.collapsed}
              collapsedBy={fc.collapsedBy}
              current={file.path === cursorPath}
              checked={viewed}
              focusHref={withQuery(reviewDiffHref(repo, id, file.path))}
              onHunks={onHunks}
              onToggleViewed={(f) => void toggleViewed(f)}
              onToggleCollapse={() => onToggleFileSection(file.path, viewed, fc.collapsed)}
              v2={v2For(file.path)}
              eager={eagerPath === file.path}
              psNumber={psNumber}
            />
            );
          })
        )}
        </div>
  );

  if (mapOpen) {
    return <ReviewMapSplit map={mapColumn} stream={stream} handleRef={splitRef} />;
  }
  return <div className="kbc-rdiff__body">{stream}</div>;
}
