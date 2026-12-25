import { useMemo, useState } from "react";
import { Link, useNavigate } from "react-router";
import type { BranchOut } from "../../api/types";
import { useBranches } from "../../hooks/useBranches";
import { usePrs } from "../../hooks/usePrs";
import { useReviews } from "../../hooks/useReviews";
import { readerUrl } from "../../lib/breadcrumbs";
import { reviewUrl } from "../../lib/codeUrl";
import { branchHasOpenReview, reasonChips, sortByAuthorTimeDesc } from "../../lib/branchReasons";
import { workspacesUrl } from "../../lib/setsUrl";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";
import { BranchAhead, BranchBehind } from "../history/BranchAheadBehind";
import MergeCheckButton from "../history/MergeCheckButton";
import StartReviewDialog from "../reviews/StartReviewDialog";

const RANKED_CAP = 8;

export interface RankedBranchListProps {
  repo: string;
  defaultBranch: string | null;
  /// V70-A10 — branch name → workspace count (`Branches.tsx`'s ONE
  /// page-level fetch); a branch absent from the map has none.
  workspaceCountsByRef?: Record<string, number>;
}

/// Zone (b) — suggested ranking. Server order when `suggest` is present;
/// RepoCard's author_time desc when an older daemon omits it.
export default function RankedBranchList({
  repo,
  defaultBranch,
  workspaceCountsByRef = {},
}: RankedBranchListProps) {
  const suggested = useBranches(repo, "suggested");
  const openReviews = useReviews(repo, "open");
  const prs = usePrs(repo);
  const navigate = useNavigate();
  const [expanded, setExpanded] = useState(false);
  const [startFor, setStartFor] = useState<string | null>(null);
  // PH2-CFIND - on a phone "Suggested" is a disclosure, closed by default (the DOM stays: the rows are
  // mounted inside the closed <details>), so the eight views are the first thing under the hero.
  const isMobile = useIsMobile();
  const [foldOpen, setFoldOpen] = useState(false);

  const reviews = openReviews.data?.reviews ?? [];
  const prByHead = useMemo(() => {
    const map = new Map<string, { number: number; title: string }>();
    for (const pr of prs.data?.prs ?? []) {
      if (!map.has(pr.head_ref)) map.set(pr.head_ref, { number: pr.number, title: pr.title });
    }
    return map;
  }, [prs.data]);

  if (suggested.isLoading) {
    // On a phone the list opens folded, so one row is the room it takes.
    return <LoadingRows rows={isMobile ? 1 : 5} rowHeight="44px" label="Loading suggested branches" />;
  }
  if (suggested.error || !suggested.data) return null;

  const all = suggested.data.branches.filter((b) => b.name !== suggested.data!.default);
  if (all.length === 0) return null;

  const hasSuggest = all.some((b) => b.suggest);
  const ranked = hasSuggest ? all : sortByAuthorTimeDesc(all);
  const visible = expanded || ranked.length <= RANKED_CAP ? ranked : ranked.slice(0, RANKED_CAP);

  const list = (
    <ul className="kbc-ranked__list">
      {visible.map((b) => (
        <RankedRow
          key={b.name}
          repo={repo}
          defaultBranch={defaultBranch}
          branch={b}
          openReviewId={
            branchHasOpenReview(b, reviews)
              ? reviews.find((r) => r.head_ref === b.name)?.id
              : undefined
          }
          pr={prByHead.get(b.name)}
          onStart={() => setStartFor(b.name)}
          workspaceCount={workspaceCountsByRef[b.name]}
          iconCta={isMobile}
        />
      ))}
    </ul>
  );
  const more =
    !expanded && ranked.length > RANKED_CAP ? (
      <button
        type="button"
        className="kbc-ranked__more"
        onClick={() => setExpanded(true)}
        data-kbc-ranked-more
      >
        Show all {ranked.length}
      </button>
    ) : null;
  const dialog = startFor ? (
    <StartReviewDialog
      repo={repo}
      initialHead={startFor}
      initialBase={defaultBranch ?? undefined}
      onClose={() => setStartFor(null)}
      onCreated={(id) => {
        setStartFor(null);
        navigate(reviewUrl(repo, id));
      }}
    />
  ) : null;

  if (isMobile) {
    return (
      <section className="kbc-ranked kbc-ranked--phone" data-kbc-ranked>
        <details
          className="kbc-ranked__fold"
          data-kbc-ranked-fold
          open={foldOpen}
          onToggle={(e) => setFoldOpen((e.target as HTMLDetailsElement).open)}
        >
          <summary className="kbc-ranked__summary">
            <h2 className="kbc-ranked__title">Suggested ({ranked.length})</h2>
          </summary>
          {list}
          {more}
        </details>
        {dialog}
      </section>
    );
  }

  return (
    <section className="kbc-ranked" data-kbc-ranked>
      <h2 className="kbc-ranked__title">Suggested</h2>
      {list}
      {more}
      {dialog}
    </section>
  );
}

function RankedRow({
  repo,
  defaultBranch,
  branch,
  openReviewId,
  pr,
  onStart,
  workspaceCount,
  iconCta = false,
}: {
  repo: string;
  defaultBranch: string | null;
  branch: BranchOut;
  openReviewId: number | undefined;
  pr: { number: number; title: string } | undefined;
  onStart: () => void;
  workspaceCount?: number;
  /// Phone: the review CTA is an icon at the end of line 1 (its `aria-label` and hooks are unchanged).
  iconCta?: boolean;
}) {
  const chips = reasonChips(branch);
  return (
    <li className="kbc-ranked__row" data-kbc-ranked-row={branch.name}>
      <div className="kbc-ranked__identity">
        <Link to={readerUrl(repo, "", branch.name)} className="kbc-ranked__name">
          {branch.name}
        </Link>
        {branch.remote && (
          <span className="kbc-reason-chip" data-kbc-ranked-remote>
            {branch.remote}
          </span>
        )}
        {pr && (
          <span className="kbc-reason-chip kbc-reason-chip--pr" data-kbc-ranked-pr={pr.number} title={pr.title}>
            #{pr.number}
          </span>
        )}
        {!!workspaceCount && (
          <Link
            to={workspacesUrl(repo, branch.name)}
            className="kbc-reason-chip"
            data-kbc-ranked-workspaces={branch.name}
          >
            {workspaceCount} workspace{workspaceCount === 1 ? "" : "s"}
          </Link>
        )}
      </div>
      <div className="kbc-ranked__chips">
        {chips.map((c) => (
          <span key={c.key} className="kbc-reason-chip" data-kbc-reason={c.key}>
            {c.label}
          </span>
        ))}
      </div>
      <div className="kbc-ranked__counts">
        <span className="kbc-ranked__ab" data-kbc-ranked-ahead={branch.ahead}>
          <BranchAhead repo={repo} defaultBranch={defaultBranch} branch={branch} /> ahead
        </span>
        <span className="kbc-ranked__ab" data-kbc-ranked-behind={branch.behind}>
          <BranchBehind repo={repo} defaultBranch={defaultBranch} branch={branch} /> behind
        </span>
        {defaultBranch !== null && defaultBranch !== branch.name ? (
          <MergeCheckButton repo={repo} from={defaultBranch} to={branch.name} />
        ) : null}
      </div>
      <div className="kbc-ranked__cta">
        {openReviewId !== undefined ? (
          <Link
            to={reviewUrl(repo, openReviewId)}
            className="kbc-ranked__cta-link"
            data-kbc-ranked-open={branch.name}
            {...(iconCta ? { "aria-label": "Open review", title: "Open review" } : {})}
          >
            {iconCta ? <Icon.OpenInReader aria-hidden /> : "Open review"}
          </Link>
        ) : (
          <button
            type="button"
            className="kbc-ranked__cta-btn"
            onClick={onStart}
            data-kbc-ranked-start={branch.name}
            {...(iconCta ? { "aria-label": "Start review", title: "Start review" } : {})}
          >
            {iconCta ? <Icon.Play aria-hidden /> : "Start review"}
          </button>
        )}
      </div>
    </li>
  );
}
