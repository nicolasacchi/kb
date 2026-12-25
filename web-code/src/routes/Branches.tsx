import { useMemo, type ReactNode } from "react";
import { useParams } from "react-router";
import BranchesHero from "../components/branches/BranchesHero";
import BranchViews from "../components/branches/BranchViews";
import BrowseAllBranches from "../components/branches/BrowseAllBranches";
import RankedBranchList from "../components/branches/RankedBranchList";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import PageHeader from "../components/PageHeader";
import ReviewTabs from "../components/nav/ReviewTabs";
import { useBranches } from "../hooks/useBranches";
import { useWorkspaceGroups } from "../hooks/useSets";
import { readerUrl } from "../lib/breadcrumbs";
import "../styles/branches.css";
import "../styles/history.css";
import "../styles/landing.css";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";

/// `/r/:repo/~branches`.
///
/// V75-M3 (D15) makes `branch-facts/1`'s VIEWS the primary surface: eight
/// URL-addressable views with the membership rules on the wire, reason
/// chips, a classed base per row, favourites, prefix folding, the conflict
/// radar and "compare with common base".
///
/// V4.L2's three zones are KEPT beneath it, inside one `<details>`: the
/// hero (still first — it answers a different question, "what is the
/// default branch"), then the suggested ranking and today's full table.
/// They are superseded, not deleted — `branches/1` is a separate, unchanged
/// endpoint, `time.spec.ts` and `branches-landing.spec.ts` select their
/// cells, and removing a working surface in the same unit that adds its
/// replacement would leave nothing to compare against. The `<details>`
/// defaults open on a small repo, matching `BrowseAllBranches`'s own
/// existing rule so the e2e fixture's visibility is unchanged.
export default function Branches() {
  // V70-A6 — root CLAUDE.md #31, ported: this list scrolls the WINDOW, so
  // one offset keyed on the full URL is the whole story. Back onto it lands
  // where the reader left, not where the browser guessed.
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const branches = useBranches(repo);
  // V70-A10 — ONE fetch for the whole page (never N+1 per row): both
  // `RankedBranchList` and `BrowseAllBranches` read this same map for
  // their own "N workspaces" chip.
  const workspaceGroups = useWorkspaceGroups(repo);
  const workspaceCountsByRef = useMemo(() => {
    const map: Record<string, number> = {};
    for (const g of workspaceGroups.data?.groups ?? []) {
      if (g.ref) map[g.ref] = g.workspaces.length;
    }
    return map;
  }, [workspaceGroups.data]);

  // The tabs and the heading ride the loading and error states too, so the
  // reader sees where they are and a failed load does not strand them.
  const withTabs = (body: ReactNode) => (
    <main className="kbc-branches" id="main">
      <ReviewTabs />
      <PageHeader title="Branches" />
      {body}
    </main>
  );
  if (branches.isLoading) {
    return withTabs(<LoadingRows rows={8} rowHeight="64px" label="Loading branches" />);
  }
  if (branches.error) {
    return withTabs(
      <StateCard
        kind="degraded"
        title="The branches did not load"
        reason={(branches.error as Error).message}
        actions={[{ label: "Try again", key: "retry-branches", onClick: () => void branches.refetch() }]}
      />,
    );
  }
  if (!branches.data) return null;

  const { default: defaultBranch, branches: rows, truncated } = branches.data;
  const defaultRow = defaultBranch ? rows.find((b) => b.name === defaultBranch) : undefined;

  return withTabs(
    <>
      {truncated && (
        <div className="kbc-branches__truncated" data-kbc-branches-truncated>
          There are more branches than this list shows.
        </div>
      )}
      <BranchesHero repo={repo} defaultBranch={defaultBranch} defaultRow={defaultRow} />
      {rows.length <= 1 ? (
        <EmptyState
          icon={<Icon.Branch />}
          title="Only one branch"
          hint={`There is nothing to compare in ${repo} yet. Another branch shows up here with how far it is ahead and behind.`}
          action={{ label: "Back to files", to: readerUrl(repo, "") }}
        />
      ) : (
        <>
          <BranchViews repo={repo} />
          {/* V80-R5 — the ranked suggestion list is a primary reading
              surface (reason chips, ahead/behind, start-review CTA), not a
              footnote — it no longer hides inside the same fold as the raw
              table. Only the RAW table (BrowseAllBranches' own `<details
              data-kbc-browse>`, unchanged markup/attrs so
              `branches-landing.spec.ts` keeps matching) stays demoted. */}
          <RankedBranchList repo={repo} defaultBranch={defaultBranch} workspaceCountsByRef={workspaceCountsByRef} />
          <BrowseAllBranches
            repo={repo}
            defaultBranch={defaultBranch}
            rows={rows}
            workspaceCountsByRef={workspaceCountsByRef}
          />
        </>
      )}
    </>,
  );
}
