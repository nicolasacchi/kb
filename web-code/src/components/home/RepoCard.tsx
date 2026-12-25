import type { ReactNode } from "react";
import { Link } from "react-router";
import { Disclosure } from "@kb/ui/Disclosure";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import type { HeadInfo, RepoListEntry } from "../../api/types";
import { useBranches } from "../../hooks/useBranches";
import { useIsMobile } from "../../hooks/useIsMobile";
import { readerUrl } from "../../lib/breadcrumbs";
import { branchesUrl, codeBasePath, commitUrl, hotspotsUrl, reviewsUrl } from "../../lib/codeUrl";
import { effectiveIntelProviders } from "../../lib/diagnostics";
import { formatCount, shortSha } from "../../lib/format";
import { fullSearchUrl } from "../../lib/searchLanes";
import { Icon } from "../iconSet";
import IconLink from "../IconLink";
import { PresenceLine } from "../PresencePulse";
import MetaLine from "../MetaLine";
import AttributionCard from "../history/AttributionCard";
import { BranchAhead, BranchBehind } from "../history/BranchAheadBehind";

const ACTIVE_BRANCHES_LIMIT = 4;
/// PH2-CSHELL — phone: the Active branches disclosure shows this many rows.
export const PHONE_BRANCH_ROWS = 2;

/// PH2-CSHELL — watcher state as a shape (never colour alone); the word stays
/// beside it. Pure, so the mapping is unit-pinned.
export function watcherMark(w: RepoListEntry["watcher"]): StateMarkState {
  return w === "watching" ? "working" : w === "polling" ? "idle" : "ended";
}

export interface PhoneFooterCell {
  key: string;
  label: string;
  to: string;
  icon: ReactNode;
}

/// PH2-CSHELL — the phone footer: six 44 px icon cells, same destinations and
/// order as the desktop `MetaLine` links. Pure given the repo name.
export function phoneFooterCells(repo: string): PhoneFooterCell[] {
  return [
    { key: "branches", label: "Branches", to: branchesUrl(repo), icon: <Icon.Branch aria-hidden /> },
    { key: "compare", label: "Compare", to: `${codeBasePath(repo, "")}/~compare`, icon: <Icon.Swap aria-hidden /> },
    { key: "todos", label: "TODOs", to: `${codeBasePath(repo, "")}/~todos`, icon: <Icon.Tasks aria-hidden /> },
    { key: "hotspots", label: "Hotspots", to: hotspotsUrl(repo), icon: <Icon.Flame aria-hidden /> },
    { key: "reviews", label: "Reviews", to: reviewsUrl(repo), icon: <Icon.ClipboardCheck aria-hidden /> },
    { key: "search", label: `Search in ${repo}`, to: fullSearchUrl("", repo), icon: <Icon.Search aria-hidden /> },
  ];
}

export interface RepoCardProps {
  repo: RepoListEntry;
}

function SkeletonLines({ count }: { count: number }) {
  return (
    <div className="kbc-home-card__skeleton" aria-hidden="true">
      {Array.from({ length: count }, (_, i) => (
        <div key={i} className="kbc-home-card__skeleton-line" />
      ))}
    </div>
  );
}

/// The HEAD chip — a repo's current branch/sha, linking to the commit page
/// hub (Phase C1). Three honest states: unborn (no commits at all — a
/// freshly `git init`'d repo), detached (a tag/sha checkout, no branch
/// name), or the ordinary named-branch case.
function HeadChip({ repoName, head }: { repoName: string; head: HeadInfo | null }) {
  if (!head || head.unborn) {
    return (
      <span className="kbc-home-card__head kbc-home-card__head--unborn" data-kbc-home-head="unborn">
        no commits yet
      </span>
    );
  }
  if (!head.sha) {
    return <span className="kbc-home-card__head">—</span>;
  }
  const label = head.branch ?? shortSha(head.sha);
  return (
    <Link
      className="kbc-home-card__head"
      to={commitUrl(repoName, head.sha)}
      title={`${head.detached ? "detached @ " : ""}${label} (${shortSha(head.sha)})`}
      data-kbc-home-head={head.sha}
    >
      {head.detached && <span className="kbc-home-card__head-tag">detached</span>}
      {label}
    </Link>
  );
}

/// F4 — one repo's dashboard card on Home: name + watcher badge + HEAD
/// chip, counts, the Active branches section (`/api/branches`), then a
/// footer link row. OL-C7: "Continue reading" / "Recent files" moved to
/// Home's Continue section and the review-store / fetch-credential
/// diagnostics to the Settings page. The branches read is an independent React Query consumer, and a failed
/// fetch renders a quiet inline note rather than breaking the whole card
/// (Home's own multi-repo fan-out must survive one repo's daemon-side
/// hiccup, same "never let one failure take down the rest" discipline as
/// kb's own federated fan-out, root CLAUDE.md invariant #28).
export default function RepoCard({ repo }: RepoCardProps) {
  const isMobile = useIsMobile();
  const branches = useBranches(repo.name);
  // S2-D (design-s2.md §S2-D) — every matching lip/1 provider, preferring
  // the new `intel_providers` vec over the legacy single-valued `intel`
  // (`lib/diagnostics.ts`'s `effectiveIntelProviders`).
  const intelProviders = effectiveIntelProviders(repo);

  const activeBranches = branches.data
    ? [...branches.data.branches]
        .filter((b) => b.name !== branches.data!.default)
        .sort((a, b) => (b.last?.author_time ?? 0) - (a.last?.author_time ?? 0))
        .slice(0, ACTIVE_BRANCHES_LIMIT)
    : null;

  return (
    <div className="kbc-home-card" data-kbc-home-card={repo.name}>
      <header className="kbc-home-card__head">
        <Link to={readerUrl(repo.name, "")} className="kbc-home-card__name" data-kbc-home-card-name>
          {repo.name}
        </Link>
        {isMobile ? (
          <span
            className="kbc-home-card__watcher"
            data-kbc-watcher-state={repo.watcher}
            title={`live-mirror watcher: ${repo.watcher}`}
          >
            <StateMark state={watcherMark(repo.watcher)} />
            {repo.watcher}
          </span>
        ) : (
          <span
            className={`kbc-repopopover__badge kbc-repopopover__badge--${repo.watcher}`}
            data-kbc-watcher-state={repo.watcher}
            title={`live-mirror watcher: ${repo.watcher}`}
          >
            {repo.watcher}
          </span>
        )}
        {repo.catching_up && (
          <span
            className="kbc-home-card__catching-up"
            data-kbc-catching-up
            title="Still walking this repo's HEAD tree or reconciling a recent git operation — some search results may be incomplete until it settles."
          >
            catching up…
          </span>
        )}
      </header>
      <div className="kbc-home-card__subhead">
        <HeadChip repoName={repo.name} head={repo.head} />
        <span className="kbc-home-card__counts">
          {formatCount(repo.file_count)} files · {formatCount(repo.symbol_count)} symbols
        </span>
      </div>

      <PresenceLine repo={repo.name} />

      {intelProviders.length > 0 && (
        <div className="kbc-home-card__intel" data-kbc-home-intel>
          {intelProviders.map((p) => (
            <span
              key={p.provider}
              className={`kbc-home-card__intel-chip kbc-home-card__intel-chip--${p.alive ? "alive" : "dead"}`}
              title={`${p.provider} (${p.langs.join(", ")})${p.server_version ? ` v${p.server_version}` : ""} — ${
                p.alive ? "alive" : "not responding"
              }`}
              data-kbc-home-intel-provider={p.provider}
              data-kbc-home-intel-alive={p.alive}
            >
              <span className="kbc-home-card__intel-dot" aria-hidden="true" />
              {p.provider}
            </span>
          ))}
        </div>
      )}

      {isMobile ? (
        <section className="kbc-home-card__section" data-kbc-home-branches>
          <Disclosure title="Active branches" count={activeBranches?.length}>
            {branches.isLoading ? (
              <SkeletonLines count={2} />
            ) : branches.error ? (
              <p className="kbc-home-card__error">Couldn't load branches</p>
            ) : activeBranches && activeBranches.length > 0 ? (
              <ul className="kbc-home-card__branchlist">
                {activeBranches.slice(0, PHONE_BRANCH_ROWS).map((b) => (
                  <li className="kbc-home-card__branch-row" key={b.name} data-kbc-home-branch-row={b.name}>
                    <Link to={readerUrl(repo.name, "", b.name)} className="kbc-home-card__branch-name">
                      {b.name}
                    </Link>
                    <span className="kbc-home-card__branch-chips">
                      <span className="kbc-home-card__chip" data-kbc-home-branch-ahead={b.ahead}>
                        <BranchAhead repo={repo.name} defaultBranch={branches.data!.default} branch={b} /> ahead
                      </span>
                      <span className="kbc-home-card__chip" data-kbc-home-branch-behind={b.behind}>
                        <BranchBehind repo={repo.name} defaultBranch={branches.data!.default} branch={b} /> behind
                      </span>
                    </span>
                  </li>
                ))}
              </ul>
            ) : (
              <p className="kbc-home-card__muted">No other branches.</p>
            )}
          </Disclosure>
        </section>
      ) : (
        <section className="kbc-home-card__section" data-kbc-home-branches>
          <h3 className="kbc-home-card__section-title">Active branches</h3>
          {branches.isLoading ? (
            <SkeletonLines count={2} />
          ) : branches.error ? (
            <p className="kbc-home-card__error">Couldn't load branches</p>
          ) : activeBranches && activeBranches.length > 0 ? (
            <ul className="kbc-home-card__branchlist">
              {activeBranches.map((b) => (
                <li className="kbc-home-card__branch-row" key={b.name} data-kbc-home-branch-row={b.name}>
                  <Link to={readerUrl(repo.name, "", b.name)} className="kbc-home-card__branch-name">
                    {b.name}
                  </Link>
                  <span className="kbc-home-card__branch-chips">
                    <span className="kbc-home-card__chip" data-kbc-home-branch-ahead={b.ahead}>
                      <BranchAhead repo={repo.name} defaultBranch={branches.data!.default} branch={b} /> ahead
                    </span>
                    <span className="kbc-home-card__chip" data-kbc-home-branch-behind={b.behind}>
                      <BranchBehind repo={repo.name} defaultBranch={branches.data!.default} branch={b} /> behind
                    </span>
                  </span>
                  {(b.attribution.confidence === "trailer" || b.attribution.confidence === "exact") && (
                    <AttributionCard attribution={b.attribution} compact />
                  )}
                </li>
              ))}
            </ul>
          ) : (
            <p className="kbc-home-card__muted">No other branches.</p>
          )}
        </section>
      )}

      {/* V80-R1 fix — the six footer links are a `MetaLine` (its own
          "·"-separated caption row) INSIDE the `<footer>` that used to wrap
          them directly: the `<footer>` is what computes to the `contentinfo`
          landmark `e2e/regions.spec.ts`'s "home" template pins (a bare
          `MetaLine` has no landmark role of its own), so dropping the
          wrapper silently deleted that landmark from the page. */}
      {isMobile ? (
        <footer className="kbc-home-card__footer kbc-home-card__footer--cells" data-kbc-home-footer-cells>
          {phoneFooterCells(repo.name).map((c) => (
            <IconLink key={c.key} to={c.to} label={c.label} icon={c.icon} className="kbc-home-card__cell" data-kbc-home-cell={c.key} />
          ))}
        </footer>
      ) : (
        <footer className="kbc-home-card__footer">
          <MetaLine
            className="kbc-home-card__links"
            items={[
              <Link to={branchesUrl(repo.name)}>Branches</Link>,
              <Link to={`${codeBasePath(repo.name, "")}/~compare`}>Compare</Link>,
              <Link to={`${codeBasePath(repo.name, "")}/~todos`}>TODOs</Link>,
              <Link to={hotspotsUrl(repo.name)}>Hotspots</Link>,
              <Link to={reviewsUrl(repo.name)}>Reviews</Link>,
              <Link to={fullSearchUrl("", repo.name)}>Search in {repo.name}</Link>,
            ]}
          />
        </footer>
      )}
    </div>
  );
}
