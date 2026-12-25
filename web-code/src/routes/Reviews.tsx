import { useMemo, useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import type { ReviewSummary, ReviewSummaryPr } from "../api/types";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import PageHeader from "../components/PageHeader";
import ReviewTabs from "../components/nav/ReviewTabs";
import AnalyticsSection from "../components/reviews/AnalyticsSection";
import InboxList from "../components/reviews/InboxList";
import StartReviewDialog from "../components/reviews/StartReviewDialog";
import UnreviewedPrsStrip from "../components/reviews/UnreviewedPrsStrip";
import { VerdictChip } from "../components/reviews/VerdictBar";
import { useReviewInbox, useReviews } from "../hooks/useReviews";
import { usePrs } from "../hooks/usePrs";
import { reviewUrl } from "../lib/codeUrl";
import { relativeTime } from "../lib/format";
import { joinInboxRows, unreviewedPrs } from "../lib/reviewInbox";
import "../styles/reviews.css";
import "../styles/review-inbox.css";
// PRR-U8 — `AnalyticsSection`'s `.kbc-stats` tile grid is defined in
// `review-room.css` (the cockpit's own stylesheet); the landing route
// pulls it in here rather than duplicating the rule set.
import "../styles/review-room.css";
import "../styles/review-analytics.css";
import { useIsMobile } from "../hooks/useIsMobile";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { tellApart } from "@kb/ui/tellApart";

/// V3.R2 → PRR-U1 (kb v0.39 "The PR Room," design-ui.md §2 S1) — `/r/{repo}/
/// ~reviews`: the Review Room landing. Four tiers, top to bottom:
///  1. INBOX — attention-ranked (server order from `GET /api/reviews/inbox`,
///     never re-sorted client-side), joined against the full reviews list
///     for `pr_meta`/`has_report`/`report_risk_score` (R4's additive
///     fields — see `lib/reviewInbox.ts`'s module doc for why the join is
///     client-side rather than a second live route).
///  2. Unreviewed PRs — `GET /api/prs` rows no review binds yet (deliberately
///     NOT part of the inbox route, which is local-only by construction —
///     see `review_inbox.rs`'s own doc on `pr_head_drift`).
///  3. All review sessions — today's table, demoted into a `<details>`
///     (`BrowseAllBranches` precedent), "Show closed" filter moved inside.
///  4. Analytics (PRR-U8, design-addendum-2.md §C) — the disposition
///     calibration instrument, a SECOND collapsed `<details>` below the
///     sessions fold (`components/reviews/AnalyticsSection.tsx`).
/// Fresh via `review.changed`/SSE invalidation on every query above, not
/// polling (the PR queries are the one documented finite-staleness
/// exception, same as `usePrs` always has been).
export default function Reviews() {
  // V70-A6 — root CLAUDE.md #31, ported: this list scrolls the WINDOW, so
  // one offset keyed on the full URL is the whole story. Back onto it lands
  // where the reader left, not where the browser guessed.
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const navigate = useNavigate();
  const [showClosed, setShowClosed] = useState(false);
  const [startOpen, setStartOpen] = useState(false);
  const isMobile = useIsMobile();

  // The demoted table respects the "Show closed" toggle; the ALL-state list
  // below is a separate query (its own cache key) used purely for joins —
  // it must never miss a closed-but-PR-bound review, regardless of the
  // toggle (RankedBranchList precedent: its own `useReviews(repo, "open")`
  // is likewise independent of this page's toggle).
  const stateFilter = showClosed ? null : ("open" as const);
  const reviews = useReviews(repo, stateFilter);
  const list = reviews.data?.reviews ?? [];
  // Two reviews of one branch carry the same title: the branch or the number tells them apart.
  const apart = tellApart(
    list.map((r) => ({ name: reviewRowTitle(r), hints: [r.head_ref, `review ${r.id}`] })),
  );

  const allReviewsQ = useReviews(repo, null);
  // `ReviewSummary` doesn't declare R4's additive fields — the wire DOES
  // carry them (`pr_binding_and_report_fields`'s splice); intersect at the
  // call site, same convention `ReviewDetailPr` already established.
  const allReviews = (allReviewsQ.data?.reviews ?? []) as ReviewSummaryPr[];
  const openCount = useMemo(() => allReviews.filter((r) => r.state === "open").length, [allReviews]);

  const inboxQ = useReviewInbox(repo, "open");
  const inboxRows = useMemo(
    () => joinInboxRows(inboxQ.data?.reviews ?? [], allReviews),
    [inboxQ.data, allReviews],
  );

  const prsQ = usePrs(repo);
  const unreviewed = useMemo(
    () => unreviewedPrs(prsQ.data?.prs ?? [], allReviews),
    [prsQ.data, allReviews],
  );

  return (
    <main className="kbc-reviews" id="main">
      {/* DK-CODEREV-A - desktop: the family tabs and Start review share ONE row, under a 20 px title; the
          all-PRs link is gone (the PRs tab above is the same door). A phone keeps its own header. */}
      <ReviewTabs
        end={
          isMobile ? undefined : (
            <button
              type="button"
              className="kbc-reviews__start"
              onClick={() => setStartOpen(true)}
              data-kbc-reviews-start
            >
              Start review
            </button>
          )
        }
      />
      <PageHeader
        size={isMobile ? undefined : "title"}
        title={`Reviews in ${repo}`}
        // PH2CREVROOM - a phone drops the lede and the all-PRs link (the tab row above already names the
        // family) and shows Start review as an icon button in the title row.
        actions={
          isMobile ? (
            <button
              type="button"
              className="kbc-reviews__start kbc-reviews__start--phone"
              onClick={() => setStartOpen(true)}
              aria-label="Start review"
              title="Start review"
              data-kbc-reviews-start
            >
              <Icon.Plus />
            </button>
          ) : undefined
        }
      />

      <section className="kbc-inbox" data-kbc-inbox>
        <h2 className="kbc-inbox__title">Needs you</h2>
        {inboxQ.isLoading ? (
          <LoadingRows rows={3} rowHeight="72px" label="Loading the inbox" />
        ) : inboxQ.error ? (
          <StateCard
            kind="degraded"
            title="The inbox did not load"
            reason={(inboxQ.error as Error).message}
            actions={[{ label: "Try again", key: "retry-inbox", onClick: () => void inboxQ.refetch() }]}
          />
        ) : inboxRows.length === 0 ? (
          isMobile ? (
            <StateCard
              kind="empty"
              title="Nothing needs you"
              reason={`${openCount} open session${openCount === 1 ? "" : "s"} below.`}
            />
          ) : (
            <EmptyState
              icon={<Icon.ClipboardCheck />}
              title="Nothing needs you"
              hint={`${openCount} open session${openCount === 1 ? "" : "s"} below.`}
              variant="inline"
            />
          )
        ) : (
          <InboxList repo={repo} rows={inboxRows} />
        )}
      </section>

      <UnreviewedPrsStrip repo={repo} prs={unreviewed} unavailableReason={prsQ.data?.unavailable_reason} />

      <details className="kbc-inbox-browse" data-kbc-browse open={list.length <= 5}>
        <summary className="kbc-inbox-browse__summary" data-kbc-browse-toggle>
          All review sessions ({list.length})
        </summary>
        <label className="kbc-reviews__filter">
          <input
            type="checkbox"
            checked={showClosed}
            onChange={(e) => setShowClosed(e.target.checked)}
            data-kbc-reviews-show-closed
          />
          Show closed
        </label>

        {reviews.isLoading ? (
          <LoadingRows rows={4} rowHeight="72px" label="Loading reviews" />
        ) : reviews.error ? (
          <StateCard
            kind="degraded"
            title="The reviews did not load"
            reason={(reviews.error as Error).message}
            actions={[{ label: "Try again", key: "retry-reviews", onClick: () => void reviews.refetch() }]}
          />
        ) : list.length === 0 ? (
          isMobile ? (
            <StateCard
              kind="empty"
              title={showClosed ? "No reviews yet" : "No open reviews"}
              reason="Tap + to start a review of a branch."
            />
          ) : (
            <EmptyState
              icon={<Icon.List />}
              title={showClosed ? "No reviews yet" : "No open reviews"}
              hint="Choose Start review to review a branch."
            />
          )
        ) : (
          <ul className="kbc-reviews__list" data-kbc-reviews-list>
            {list.map((r, i) => (
              <ReviewRow key={r.id} repo={repo} review={r} apart={apart[i] ?? null} />
            ))}
          </ul>
        )}
      </details>

      <AnalyticsSection repo={repo} />

      {startOpen && (
        <StartReviewDialog
          repo={repo}
          onClose={() => setStartOpen(false)}
          onCreated={(id) => {
            setStartOpen(false);
            navigate(reviewUrl(repo, id));
          }}
        />
      )}
    </main>
  );
}

function reviewRowTitle(review: ReviewSummary): string {
  return review.title?.trim() || review.head_ref;
}

function ReviewRow({ repo, review, apart }: { repo: string; review: ReviewSummary; apart: string | null }) {
  const title = reviewRowTitle(review);
  const files = review.files_count;
  const viewed = review.viewed_count;
  const pct = files > 0 ? Math.round((viewed / files) * 100) : 0;

  return (
    <li className="kbc-reviews__row" data-kbc-reviews-row={review.id} data-kbc-reviews-state={review.state}>
      <Link to={reviewUrl(repo, review.id)} className="kbc-reviews__row-title" data-kbc-reviews-row-link={review.id}>
        {title}
      </Link>
      {/* V80-R3 — verdict/refs/progress grouped onto ONE readable sub-line
          below the title, all sharing the same `--fs-sm` scale (was a flat
          flex-wrap of differently-sized fragments that read as scattered
          fine print). Every existing `data-kbc-*` hook stays exactly where
          it was — this only adds a wrapper. */}
      <div className="kbc-reviews__row-line">
        <span className="kbc-reviews__row-refs">
          <code>{review.head_ref}</code>
          <span aria-hidden="true">→</span>
          <code>{review.base_ref}</code>
        </span>
        <span className="kbc-reviews__row-meta">
          {apart && `${apart} · `}
          {review.latest_ps != null ? `ps${review.latest_ps}` : "no patchset yet"}
          {review.state === "closed" && <span className="kbc-reviews__badge kbc-reviews__badge--closed">closed</span>}
          {review.verdict && (
            <span
              data-kbc-reviews-verdict={review.verdict.state}
              data-kbc-reviews-verdict-stale={review.verdict_stale ? "true" : undefined}
            >
              <VerdictChip
                verdict={review.verdict}
                stale={review.verdict_stale}
                latestPs={review.latest_ps}
              />
            </span>
          )}
        </span>
        <div
          className="kbc-reviews__progress"
          title={`${viewed}/${files} viewed`}
          data-kbc-reviews-progress={`${viewed}/${files}`}
        >
          <div className="kbc-reviews__progress-bar" style={{ width: `${pct}%` }} />
          <span className="kbc-reviews__progress-label">
            {viewed}/{files}
          </span>
        </div>
        {review.open_annotations > 0 && (
          <span className="kbc-reviews__ann-badge" data-kbc-reviews-ann={review.open_annotations}>
            {review.open_annotations} open
          </span>
        )}
        <span className="kbc-reviews__row-time" title={new Date(review.updated_at * 1000).toLocaleString()}>
          {relativeTime(review.updated_at)}
        </span>
      </div>
    </li>
  );
}
