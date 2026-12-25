import { Link } from "react-router";
import { useAgentReplyToast, useReviewComments } from "../../hooks/useReviewComments";
import { useReviewFindings } from "../../hooks/useReviews";
import { useSessionDiff } from "../../hooks/useSessionDiff";
import { Icon } from "../iconSet";
import AskAgentCard from "./AskAgentCard";
import ReviewThreadsCard from "./ReviewThreadsCard";
// ── V73-K2b (kbc-review/1) — the Document tab's ref jump list ──
import RefCardsCard from "./RefCardsCard";
import type { ReviewDocCard } from "../../api/types";
// ── PRR-U56 (§2 S2 side panel — Publish card + addendum-2 §F's Suggestions
// batch card) ──
import PublishCard from "./PublishCard";
import SuggestionsBatchCard from "./SuggestionsBatchCard";
import { densityToggleTitle } from "./roomDesk";
import type { FindingSeverityFilter } from "./ReviewThreadsCard";
import { StateCard } from "@kb/ui/StateCard";

export interface ReviewSidePanelProps {
  repo: string;
  id: number;
  ps: string;
  sessionId: string | null;
  onOpenFile: (path: string) => void;
  /// V4.M1 — phone-only: `role="dialog"` / `aria-modal` / labelled ✕.
  /// `false` on desktop so the in-grid `<aside>` stays byte-identical
  /// (root CLAUDE.md invariant #30, InspectorRail's `asSheet`).
  asSheet?: boolean;
  onMobileClose?: () => void;
  /// PRR-U56 — opens the `PublishPreview` modal (owned/rendered by
  /// `ReviewDetail.tsx`, which also owns the `?publish=1` URL sync).
  onOpenPublishPreview: () => void;
  /// PRR-F (design-addendum-2.md §A) — threaded to `ReviewThreadsCard`'s
  /// "GitHub (N)" filter chip; `undefined` for a non-PR-bound review.
  prNumber?: number;
  /// V73-K2b — the document's resolved ref cards, in wire order. `undefined`
  /// on every tab but Document, so the card simply is not there rather than
  /// being an empty list a reader would have to interpret. This panel does
  /// NOT fetch them: `ReviewDetail` owns the one `useReviewDoc` query and
  /// both the center and this rail render what it returned (the "one read,
  /// two renderers" rule the dossier already follows).
  docCards?: ReviewDocCard[];
  focusedRef?: string | null;
  onFocusRef?: (ref: string) => void;
  /// V80-M4 — the active patchset's tip sha, threaded to
  /// `ReviewThreadsCard`'s "open in reader" link. Absent ⇒ that link is
  /// simply not rendered yet (the review's files/patchsets query hasn't
  /// resolved).
  tipSha?: string;
  /// V76-R2a — the rail dock's desktop header: density toggle + collapse
  /// buttons (the mouse doors for `review.density-toggle` /
  /// `review.rail.toggle`), and the lifted findings severity filter the
  /// Report hero's count chips drive. All absent on mobile (the sheet head
  /// above already owns close) or when the hero is not in play.
  density?: "comfortable" | "compact";
  onToggleDensity?: () => void;
  onCollapseRail?: () => void;
  findingSeverityFilter?: FindingSeverityFilter;
  onFindingSeverityFilter?: (f: FindingSeverityFilter) => void;
}

export default function ReviewSidePanel({
  repo,
  id,
  ps,
  sessionId,
  onOpenFile,
  asSheet = false,
  onMobileClose,
  onOpenPublishPreview,
  prNumber,
  docCards,
  focusedRef = null,
  onFocusRef,
  tipSha,
  density,
  onToggleDensity,
  onCollapseRail,
  findingSeverityFilter,
  onFindingSeverityFilter,
}: ReviewSidePanelProps) {
  const sessionDiff = useSessionDiff(sessionId ?? undefined, repo, !!sessionId);

  // PRR-U4 (§4) — the "✳ claude replied" toast. Reuses the SAME query keys
  // `ReviewThreadsCard` below already subscribes to (`useReviewComments`/
  // `useReviewFindings` dedupe by key — TanStack Query shares the cache
  // entry + network fetch across both mounts, no extra round-trip).
  const commentsQ = useReviewComments(repo, id, ps, true);
  const findingsQ = useReviewFindings(repo, id, { ps });
  useAgentReplyToast(repo, id, commentsQ.data, findingsQ.data?.findings ?? []);

  return (
    <aside
      className="kbc-review__side"
      data-region="review-side"
      {...(asSheet
        ? {
            id: "kbc-review-sheet",
            role: "dialog" as const,
            "aria-modal": true,
            "aria-label": "Review panel",
          }
        : {})}
    >
      {onMobileClose && (
        <div className="kbc-review__sheet-head">
          <span className="kbc-review__sheet-lab">Review panel</span>
          <button
            type="button"
            className="kbc-review__sheet-x"
            onClick={onMobileClose}
            aria-label="close review panel"
            data-kbc-review-sheet-close
          >
            <Icon.X />
          </button>
        </div>
      )}
      {/* V76-R2a — the desktop rail dock's header strip: the mouse doors
          for `review.density-toggle` and `review.rail.toggle`. Not rendered
          on mobile, where the sheet head above owns the close affordance. */}
      {!asSheet && (onToggleDensity || onCollapseRail) && (
        <div className="kbc-review__rail-head" data-kbc-review-rail-head>
          <span className="kbc-review__rail-lab">Review panel</span>
          {onToggleDensity && (
            <button
              type="button"
              className="kbc-review__rail-btn"
              onClick={onToggleDensity}
              aria-pressed={density === "compact"}
              title={densityToggleTitle(density ?? "comfortable")}
              data-kbc-review-density-toggle
            >
              <Icon.List /> {density === "compact" ? "Compact" : "Comfortable"}
            </button>
          )}
          {onCollapseRail && (
            <button
              type="button"
              className="kbc-review__rail-btn"
              onClick={onCollapseRail}
              aria-label="hide the review panel"
              title="Hide the review panel (Space i)"
              data-kbc-review-rail-collapse
            >
              <Icon.Collapse />
            </button>
          )}
        </div>
      )}
      {docCards && docCards.length > 0 && onFocusRef && (
        <RefCardsCard cards={docCards} focusedRef={focusedRef} onFocus={onFocusRef} />
      )}

      <ReviewThreadsCard
        repo={repo}
        reviewId={id}
        ps={ps}
        onOpenFile={onOpenFile}
        prNumber={prNumber}
        sevFilter={findingSeverityFilter}
        onSevFilter={onFindingSeverityFilter}
        tipSha={tipSha}
      />

      {/* The key: the text typed for one review must not follow the reader to the next. */}
      <AskAgentCard key={`${repo}:${id}`} repo={repo} reviewId={id} />

      {/* ── PRR-U56 — Suggestions batch apply + Publish preview cards ── */}
      <SuggestionsBatchCard repo={repo} reviewId={id} ps={ps} />
      <PublishCard reviewId={id} onOpenPreview={onOpenPublishPreview} />

      {/* DK-CODEREV-A - the desktop rail drops the Intent card when there is no session to show; a phone keeps it. */}
      {(sessionId != null || asSheet) && (
        <section className="kbc-review__card kbc-review__intent" data-kbc-review-intent>
          <h2 className="kbc-review__card-title">Intent</h2>
          {sessionId == null ? (
            <p className="kbc-review__card-empty" data-kbc-review-intent-empty>
              No agent session is known for this review.
            </p>
          ) : sessionDiff.isError ? (
            <p className="kbc-review__card-empty" data-kbc-review-intent-loopback>
              The session can only be read on the machine that runs kb-code.
            </p>
          ) : sessionDiff.isLoading ? (
            <StateCard size="inline" kind="loading" title="Loading session…" />
          ) : (
            <p className="kbc-review__card-empty">
              Session{" "}
              <Link to={`/session/${encodeURIComponent(sessionId)}/diff`} data-kbc-review-intent-link>
                {sessionId}
              </Link>
            </p>
          )}
        </section>
      )}
    </aside>
  );
}
