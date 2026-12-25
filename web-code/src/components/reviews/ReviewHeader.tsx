import { useState, type ReactNode } from "react";
import { Link, useNavigate } from "react-router";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { ApiError } from "../../api/client";
import type { ReviewDetail, ReviewDetailPr, ReviewFileRow, ReviewPatchset, ReviewReport } from "../../api/types";
import { useConfirm } from "../ConfirmProvider";
import {
  useDeleteReview,
  usePatchReview,
  useSnapshotReview,
} from "../../hooks/useReviews";
import { useReviewStoreCard } from "../../hooks/useReviewStore";
import { reviewDiffHref, reviewsUrl } from "../../lib/codeUrl";
import { setCurrentReview, useCurrentReview } from "../../lib/currentReview";
import { shortSha } from "../../lib/format";
import { baseExplained, forgeUnverified, type StoreCardFailure } from "../../lib/reviewBase";
import { toast } from "../../lib/toast";
import { useIsMobile } from "../../hooks/useIsMobile";
import MetaLine from "../MetaLine";
import { Icon } from "../iconSet";
import { moreRows, roomHeaderPlan } from "./reviewPhone";
import AgentVerdictCard from "./AgentVerdictCard";
import BaseChip, { BaseWarningChips, ForgeUnverifiedChip, StoreUnknownChip, useBaseVerbs } from "./BaseChip";
import DialecticLedger from "./DialecticLedger";
import PrChip from "./PrChip";
import StalenessBanner from "./StalenessBanner";
import VerdictBar from "./VerdictBar";

// V70-A3S — this used to be a SECOND, weaker copy of `codeUrl.ts`'s
// `reviewDiffHref` (no `opts`/`finding=`/`overlay=` support), predating
// PRR-U3's canonicalization into `codeUrl.ts` (see that module's own
// header comment on the duplication's history). Re-exported here (rather
// than inlined at each call site) so the four existing `from
// "./ReviewHeader"` importers (`ReviewFileItem.tsx`, `FindingCard.tsx`,
// `ReviewThreadsCard.tsx`, `ReadingOrderPanel.tsx`) keep working unchanged
// — ONE implementation, same import path. Imported above (not just
// re-exported) so this file's OWN JSX below can still call it directly.
export { reviewDiffHref };

export function isLoopbackRefusal(e: unknown): boolean {
  return e instanceof ApiError && e.status === 404;
}

export const LOOPBACK_HINT =
  "This only works on the machine that runs kb-code.";

export function msg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

export interface ReviewHeaderProps {
  repo: string;
  id: number;
  review: ReviewDetail;
  activePs: ReviewPatchset | undefined;
  files: ReviewFileRow[];
  /// PRR-U2 — the authored report, when one exists (`undefined` otherwise);
  /// `AgentVerdictCard` renders nothing when neither this nor a verdict
  /// signal is present, so passing `undefined` degrades to today's
  /// plain-`VerdictBar` header exactly (§2 S2: "No report → strip collapses
  /// to the plain VerdictBar exactly as today").
  report?: ReviewReport;
}

export default function ReviewHeader({ repo, id, review, activePs, files, report }: ReviewHeaderProps) {
  const navigate = useNavigate();
  const isMobile = useIsMobile();
  const [moreOpen, setMoreOpen] = useState(false);
  const confirm = useConfirm();
  const snapshot = useSnapshotReview(repo);
  const patch = usePatchReview(repo);
  const del = useDeleteReview(repo);
  // RS-U11 — `store.forge_verified`/`forge_kind` is a STORE-level fact
  // (D8), not a per-review one; renders nothing while still loading or
  // when the repo has no store row yet (`forgeUnverified` degrades to
  // `false` on either).
  //
  // A card that FAILED to load is a third case, and `forgeUnverified`
  // cannot see it: the card route is loopback-only (the router pins the
  // whole `/repos/{name}/store` family there — it reports `store.git_dir`,
  // the daemon's absolute state path), so a remote session's `getJson`
  // throws on a bodyless 404 and `storeQ.data` is `undefined` — the exact
  // shape of "no store row yet". Left alone, that drops the D8 signal in
  // silence in precisely the non-GitHub configuration it exists for, so the
  // error state renders `StoreUnknownChip` instead: the store's state is
  // UNKNOWN, which is neither "no store" nor "verified". Still loading is
  // deliberately NOT covered — nothing is claimed in either direction there.
  const storeQ = useReviewStoreCard(repo);
  const showForgeUnverified = forgeUnverified(storeQ.data?.store ?? null);
  // Scoped to a card that yielded NO store row at all: an error over a card
  // already in hand is a failed refresh, not an unknown store, and the forge
  // answer from that card still stands. The condition below is the one that
  // leaves the header with nothing to say — the remote-session case above.
  const storeCardFailure: StoreCardFailure | null =
    storeQ.isError && storeQ.data === undefined
      ? isLoopbackRefusal(storeQ.error)
        ? "loopback"
        : "transport"
      : null;

  const viewedCount = files.filter((f) => f.viewed && !f.viewed_stale).length;
  const filesCount = files.length;
  const pct = filesCount > 0 ? Math.round((viewedCount / filesCount) * 100) : 0;
  const title = review.title?.trim() || review.head_ref;
  const reviewPr = review as ReviewDetailPr;
  const baseVerbs = useBaseVerbs(id);
  const latestPs = review.patchsets.length > 0 ? review.patchsets[review.patchsets.length - 1].ps_number : null;
  // V80-M3 — `ReviewDetail.tsx`'s own mount effect already auto-sets this on
  // entry (no click needed); this button is for the operator who's read
  // several rooms since and wants to pick one back explicitly.
  const currentReview = useCurrentReview(repo);
  const isWorkingThis = currentReview?.id === String(id);
  function onWorkThis() {
    setCurrentReview(repo, { id: String(id), title });
  }

  async function onSnapshot() {
    try {
      await snapshot.mutateAsync(id);
      toast.ok("Patchset captured");
    } catch (e) {
      toast.err(isLoopbackRefusal(e) ? LOOPBACK_HINT : `snapshot failed: ${msg(e)}`);
    }
  }

  async function onToggleState() {
    const next = review.state === "open" ? "closed" : "open";
    try {
      await patch.mutateAsync({ id, input: { state: next } });
      toast.ok(next === "closed" ? "Review closed" : "Review reopened");
    } catch (e) {
      toast.err(isLoopbackRefusal(e) ? LOOPBACK_HINT : `couldn't update state: ${msg(e)}`);
    }
  }

  async function onDelete() {
    const ok = await confirm({
      title: `Delete review #${id}?`,
      body: "Removes the review row, patchset refs, and viewed tracking. This can't be undone.",
      confirmLabel: "Delete",
    });
    if (!ok) return;
    try {
      await del.mutateAsync(id);
      toast.ok("Review deleted");
      navigate(reviewsUrl(repo));
    } catch (e) {
      toast.err(isLoopbackRefusal(e) ? LOOPBACK_HINT : `couldn't delete: ${msg(e)}`);
    }
  }

  if (isMobile) {
    const warningChips =
      (showForgeUnverified ? 1 : 0) + (storeCardFailure ? 1 : 0) + review.warnings.length;
    const plan = roomHeaderPlan(true, reviewPr, report !== undefined, warningChips, latestPs);
    const specs = moreRows(review, isWorkingThis, {
      snapshot: snapshot.isPending,
      patch: patch.isPending,
      del: del.isPending,
    });
    const handlers: Record<string, () => void> = {
      "work-this": onWorkThis,
      snapshot: () => void onSnapshot(),
      "toggle-state": () => void onToggleState(),
      delete: () => void onDelete(),
    };
    const icons: Record<string, ReactNode> = {
      "work-this": <Icon.Target />,
      tour: <Icon.Route />,
      snapshot: <Icon.Camera />,
      "toggle-state": <Icon.Archive />,
      delete: <Icon.Trash />,
    };
    const rows: MoreRow[] = specs.map((r) => ({
      icon: icons[r.key],
      label: r.label,
      danger: r.danger,
      disabled: r.disabled,
      attrs: { [r.hook]: "" },
      ...(r.key === "tour"
        ? { href: `${reviewDiffHref(repo, id)}?tour=1` }
        : { onSelect: handlers[r.key] }),
    }));
    // A base that follows no branch: what that means, and the two verbs the desktop chip's menu carries.
    const explained = baseExplained(review.base);
    if (explained) {
      rows.push(
        { kind: "heading", label: "What this is compared with" },
        ...baseVerbs.map((v, i) => ({
          icon: v.icon,
          label: v.label,
          caption: i === 0 ? explained : undefined,
          disabled: v.disabled,
          attrs: v.attrs,
          onSelect: v.run,
        })),
      );
    }
    // Not a <header>: outside a section that is a second page banner beside the app's own bar.
    return (
      <div className="kbc-review__head kbc-review__head--phone" data-kbc-review-head-phone>
        <div className="kbc-review__head-row">
          <Link
            to={reviewsUrl(repo)}
            className="kbc-review__back"
            data-kbc-review-back
            aria-label="Reviews"
            title="Reviews"
          >
            <Icon.ArrowLeft />
          </Link>
          <h1 className="kbc-review__title" data-kbc-review-title>
            {title}
          </h1>
          <span
            className={`kbc-review__statemark kbc-review__statemark--${review.state}`}
            role="img"
            aria-label={`review ${review.state}`}
            title={review.state}
            data-kbc-review-state
          />
          <Link
            to={reviewDiffHref(repo, id)}
            className="kbc-review__iconbtn"
            aria-label="Open full page"
            title="Open full page"
            data-kbc-rdiff-open
          >
            <Icon.OpenInReader />
          </Link>
          <button
            type="button"
            className="kbc-review__iconbtn"
            aria-label="More review actions"
            title="More"
            aria-haspopup="dialog"
            onClick={() => setMoreOpen(true)}
            data-kbc-review-more
          >
            <Icon.More />
          </button>
        </div>
        <div
          className="kbc-review__progress"
          role="progressbar"
          aria-label={`${viewedCount} of ${filesCount} files viewed`}
          aria-valuemin={0}
          aria-valuemax={filesCount}
          aria-valuenow={viewedCount}
          title={`${viewedCount}/${filesCount} viewed`}
          data-kbc-review-progress={`${viewedCount}/${filesCount}`}
        >
          <div className="kbc-review__progress-bar" style={{ width: `${pct}%` }} />
        </div>
        <MetaLine
          className="kbc-review__meta"
          items={[
            <span key="refs" className="kbc-review__refs">
              <code>{review.head_ref}</code>
              <span aria-hidden="true">→</span>
              <BaseChip reviewId={id} base={review.base} menu={false} />
            </span>,
            activePs && `ps${activePs.ps_number}`,
            `${viewedCount}/${filesCount} viewed`,
          ]}
        />
        {plan.statusLine !== null && (
          <div className="kbc-review__status" title={plan.statusLine} data-kbc-review-status>
            {plan.showWarnings && (
              <div className="kbc-review__base-warnings" data-kbc-review-base-warnings>
                {showForgeUnverified && <ForgeUnverifiedChip />}
                {storeCardFailure && <StoreUnknownChip failure={storeCardFailure} detail={msg(storeQ.error)} />}
                <BaseWarningChips warnings={review.warnings} />
              </div>
            )}
            {plan.showPr && <PrChip repo={repo} reviewId={id} review={reviewPr} />}
            {plan.showStaleness && <StalenessBanner review={review} latestPs={latestPs} />}
          </div>
        )}
        <VerdictBar repo={repo} reviewId={id} review={review} />
        {report && <DialecticLedger repo={repo} reviewId={id} review={review} report={report} />}
        <MoreSheet
          open={moreOpen}
          onClose={() => setMoreOpen(false)}
          title="Review actions"
          rows={rows}
          renderLink={(href, children, className, onNavigate) => (
            <Link to={href} className={className} onClick={onNavigate} data-kbc-review-tour-start>
              {children}
            </Link>
          )}
        />
      </div>
    );
  }

  // DK-CODEREV-A - the desktop header: one row of title, state, progress, icon buttons and the verdict;
  // the secondary verbs (Close/Reopen, Delete) sit in ONE More menu. Every `data-kbc-review-*` hook stays
  // on the element that carried it.
  const deskRows = moreRows(review, isWorkingThis, {
    snapshot: snapshot.isPending,
    patch: patch.isPending,
    del: del.isPending,
  }).filter((r) => r.key === "toggle-state" || r.key === "delete");
  const deskHandlers: Record<string, () => void> = {
    "toggle-state": () => void onToggleState(),
    delete: () => void onDelete(),
  };
  const deskIcons: Record<string, ReactNode> = {
    "toggle-state": review.state === "open" ? <Icon.Archive /> : <Icon.Undo />,
    delete: <Icon.Trash />,
  };
  const moreItems: MenuItem[] = deskRows.map((r) => ({
    id: r.key,
    label: r.label,
    icon: deskIcons[r.key],
    tone: r.danger ? ("danger" as const) : undefined,
    disabled: r.disabled,
    attrs: { [r.hook]: "" },
    onSelect: deskHandlers[r.key],
  }));
  const verdict = <VerdictBar repo={repo} reviewId={id} review={review} />;

  return (
    <div className="kbc-review__head kbc-review__head--desk">
      <div className="kbc-review__head-row">
        <Link
          to={reviewsUrl(repo)}
          className="kbc-review__back"
          data-kbc-review-back
          aria-label="Reviews"
          title="Reviews"
        >
          <Icon.ArrowLeft />
        </Link>
        <h1 className="kbc-review__title" data-kbc-review-title>
          {title}
        </h1>
        <span className={`kbc-review__state kbc-review__state--${review.state}`} data-kbc-review-state>
          <span className="kbc-review__statedot" aria-hidden="true" />
          {review.state}
        </span>
        <div
          className="kbc-review__progress"
          title={`${viewedCount}/${filesCount} viewed`}
          data-kbc-review-progress={`${viewedCount}/${filesCount}`}
        >
          <div className="kbc-review__progress-bar" style={{ width: `${pct}%` }} />
          <span className="kbc-review__progress-label">
            {viewedCount}/{filesCount}
          </span>
        </div>
        <div className="kbc-review__tools" role="group" aria-label="review actions">
          <IconBtn
            className="kbc-review__tool"
            label={isWorkingThis ? "Working this review" : "Work this review"}
            titleText="Makes this the current review. Files you open in the reader next show its comments"
            icon={<Icon.Target />}
            word={isWorkingThis ? "Working this review ✓" : "Work this review"}
            onClick={onWorkThis}
            disabled={isWorkingThis}
            aria-pressed={isWorkingThis}
            attrs={{ "data-kbc-review-work-this": "" }}
          />
          <Link
            to={reviewDiffHref(repo, id)}
            className={iconBtnClass({ look: true, className: "kbc-review__tool" })}
            aria-label="Open full page"
            title="Open full page"
            data-kbc-rdiff-open
          >
            <Icon.OpenInReader />
          </Link>
          <Link
            to={`${reviewDiffHref(repo, id)}?tour=1`}
            className={iconBtnClass({ look: true, className: "kbc-review__tool" })}
            aria-label="Guided tour"
            title="Guided tour: the files in reading order, with their findings and your open threads"
            data-kbc-review-tour-start
          >
            <Icon.Route />
          </Link>
          <IconBtn
            className={iconBtnClass({ look: true, className: "kbc-review__tool" })}
            label={snapshot.isPending ? "Capturing…" : "Snapshot now"}
            icon={<Icon.Camera />}
            onClick={() => void onSnapshot()}
            disabled={snapshot.isPending || review.state !== "open"}
            attrs={{ "data-kbc-review-snapshot": "" }}
          />
          <Menu
            align="end"
            trigger={{
              className: iconBtnClass({ look: true, className: "kbc-review__tool" }),
              label: "More review actions",
              icon: <Icon.More />,
              attrs: { "data-kbc-review-more": "" },
            }}
            items={moreItems}
          />
        </div>
        {verdict}
      </div>
      <div className="kbc-review__refs">
        <code>{review.head_ref}</code>
        <Icon.Chevron aria-hidden="true" />
        <BaseChip reviewId={id} base={review.base} />
        {activePs && (
          <span className="kbc-reviews__row-time">
            · ps{activePs.ps_number} @ {shortSha(activePs.tip_sha_full || activePs.tip_sha)} ·{" "}
            {activePs.commit_count} commit{activePs.commit_count === 1 ? "" : "s"}
          </span>
        )}
      </div>
      {(showForgeUnverified || storeCardFailure || review.warnings.length > 0) && (
        <div className="kbc-review__base-warnings" data-kbc-review-base-warnings>
          {showForgeUnverified && <ForgeUnverifiedChip />}
          {storeCardFailure && <StoreUnknownChip failure={storeCardFailure} detail={msg(storeQ.error)} />}
          <BaseWarningChips warnings={review.warnings} />
        </div>
      )}
      <PrChip repo={repo} reviewId={id} review={reviewPr} />
      <StalenessBanner review={review} latestPs={latestPs} />
      {report && (
        <div className="kbc-verdicts kbc-verdicts--desk" data-kbc-verdict-dialectic>
          <AgentVerdictCard report={report} repo={repo} reviewId={id} />
        </div>
      )}
      {report && <DialecticLedger repo={repo} reviewId={id} review={review} report={report} />}
    </div>
  );
}
