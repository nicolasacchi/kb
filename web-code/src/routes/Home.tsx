import { LoadingRows } from "@kb/ui/LoadingRows";
import { Link } from "react-router";
import DaemonStatus from "../components/home/DaemonStatus";
import HomeContinue from "../components/home/HomeContinue";
import HomeNeedsYou from "../components/home/HomeNeedsYou";
import RepoCard from "../components/home/RepoCard";
import EmptyState from "../components/EmptyState";
import LoadFailed from "../components/LoadFailed";
import MetaLine from "../components/MetaLine";
import PageHeader from "../components/PageHeader";
import IconLink from "../components/IconLink";
import { Icon } from "../components/iconSet";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { useInboxAttention } from "../hooks/useInboxAttention";
import { useIsMobile } from "../hooks/useIsMobile";
import { useRepos } from "../hooks/useRepos";
import { formatCount } from "../lib/format";
import "../styles/home.css";

/// OL-C7 — Home is a place, not a status page. Top to bottom: where you were
/// (the Continue hero, with real code under it), what needs you (only the
/// non-empty inbox lanes), then your repos. Diagnostics (review store, fetch
/// credential, remote-mutation flag) live on the Settings page; Home keeps a
/// one-line "Daemon status -> Settings" link at the bottom.
export default function Home() {
  const isMobile = useIsMobile();
  const attention = useInboxAttention();
  const repos = useRepos();
  const list = repos.data?.repos ?? [];
  const catchingUp = list.filter((r) => r.catching_up).map((r) => r.name);
  const totals = list.reduce(
    (acc, r) => ({ files: acc.files + r.file_count, symbols: acc.symbols + r.symbol_count }),
    { files: 0, symbols: 0 },
  );

  return (
    <main className="kbc-home" id="main">
      <PageHeader
        title="kb-code"
        // PH2-CSHELL — a phone has no ⌘K: the lede is not rendered there (TSX,
        // not CSS: a coarse-pointer desktop-width viewport keeps it).
        lede={
          isMobile ? undefined : (
            <>
              Press <kbd>⌘K</kbd> to search across every repo.
            </>
          )
        }
        actions={
          // S2-A — the unified inbox's second documented entry point
          // besides the TopBar inbox icon link. Phone: a 44 px icon cell.
          isMobile ? (
            <IconLink
              to="/~inbox"
              label="Inbox"
              icon={<Icon.Inbox aria-hidden />}
              className="kbc-home__inbox-link kbc-home__inbox-link--cell"
              data-kbc-home-inbox
            >
              {attention !== null && attention > 0 && <AttentionMark kind="asks" />}
            </IconLink>
          ) : (
            <Link to="/~inbox" className="kbc-home__inbox-link" data-kbc-home-inbox>
              <Icon.Inbox width={13} height={13} aria-hidden />
              Inbox
              {/* DK-CODE-A — the one counted Inbox link: the cached count (never fetched here). */}
              {attention !== null && attention > 0 && (
                <span className="kbc-home__inbox-count" data-kbc-home-inbox-count>
                  {attention}
                </span>
              )}
            </Link>
          )
        }
      />
      <MetaLine
        className="kbc-home__meta"
        items={[
          list.length > 0 ? (
            <span data-kbc-home-summary>
              {list.length} repo{list.length === 1 ? "" : "s"} · {formatCount(totals.files)} file
              {totals.files === 1 ? "" : "s"} · {formatCount(totals.symbols)} symbol
              {totals.symbols === 1 ? "" : "s"}
            </span>
          ) : (
            // Holds the line, so the sections below do not drop when it fills.
            repos.isLoading && <span aria-hidden="true">{"\u00a0"}</span>
          ),
        ]}
      />

      <div className="kbc-home__lanes" data-kbc-home-lanes>
        <HomeContinue />
        <HomeNeedsYou />
      </div>

      <div className="kbc-home__section kbc-home__section--repos">
        <div className="kbc-home__labelrow">
          <h2 className="kbc-home__label">Repos</h2>
          {/* Normal work, not a fault: a sentence beside the title, no warning card. */}
          {catchingUp.length > 0 && (
            <span className="kbc-home__catching" role="status" data-kbc-home-catching-up>
              Still indexing {catchingUp.join(", ")}. Until it is done a search may miss a file.
            </span>
          )}
        </div>
        {repos.error && (
          <LoadFailed
            what="the repos"
            error={repos.error}
            onRetry={() => void repos.refetch()}
            stale={repos.data !== undefined}
            headingLevel={3}
          />
        )}
        {repos.isLoading ? (
          <LoadingRows rows={1} rowHeight="240px" label="Loading repos" />
        ) : !repos.data ? null : list.length === 0 ? (
          <EmptyState
            icon={<Icon.Folder />}
            title="No repos configured"
            hint={
              <>
                Add one under <code>[[repos]]</code> in <code>kb-code.toml</code>, then restart the daemon.
              </>
            }
          />
        ) : (
          <div className="kbc-home__grid" data-kbc-home-grid>
            {list.map((r) => (
              <RepoCard key={r.name} repo={r} />
            ))}
          </div>
        )}
      </div>

      {list.length > 0 && <DaemonStatus />}
    </main>
  );
}
