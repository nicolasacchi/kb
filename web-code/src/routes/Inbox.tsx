// S2-A — kb-code v6.0 "One Inbox" (design-s2.md §S2-A). Top-level,
// repo-less page: `GET /api/inbox`'s three lanes, each keeping its own
// source ordering (never a merged cross-lane score — see
// `api/types.ts`'s `UnifiedInboxOut` doc). Finite staleTime + manual
// Refresh (`hooks/useUnifiedInbox.ts`'s own doc has the full no-SSE-tie
// rationale) rather than a loading spinner on every mount.
import { Link } from "react-router";
import type { UnifiedInboxAnnotationRow } from "../api/types";
import LoadFailed from "../components/LoadFailed";
import { Icon } from "../components/iconSet";
import PageHeader from "../components/PageHeader";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import InboxList from "../components/reviews/InboxList";
import { useIdentity } from "../hooks/useIdentity";
import { useIsMobile } from "../hooks/useIsMobile";
import { useUnifiedInbox } from "../hooks/useUnifiedInbox";
import {
  annotationReaderUrl,
  computeInboxBadge,
  groupByRepo,
  inboxCounts,
  kbArtifactUrl,
  kbCommentUrl,
  kbLaneState,
  kbLinkBase,
  truncationCaption,
} from "../lib/unifiedInbox";
import { joinInboxRows } from "../lib/reviewInbox";
import { relativeTime } from "../lib/format";
import "../styles/review-inbox.css";
import "../styles/inbox.css";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";

/// DK-CODE-A — desktop Refresh: an icon button named "Refresh" (the phone cell
/// keeps its own longer name, pinned by the phone spec), busy while it fetches.
export function InboxRefreshIcon({ fetching, onClick }: { fetching: boolean; onClick: () => void }) {
  return (
    <IconBtn
      className={iconBtnClass({
        look: true,
        className: "kbc-inboxpage__refresh-icon" + (fetching ? " is-spinning" : ""),
      })}
      label="Refresh"
      icon={<Icon.Refresh aria-hidden />}
      attrs={{ "data-kbc-inbox-refresh": "" }}
      onClick={onClick}
      disabled={fetching}
      aria-busy={fetching}
    />
  );
}

/// A lane with nothing in it: one line under its title. Three empty lanes used
/// to be three cards with an icon each, and pushed the one with work off the
/// screen.
function LaneEmpty({ children }: { children: string }) {
  return <p className="kbc-inboxpage__empty">{children}</p>;
}

export default function Inbox() {
  // V70-A6 — root CLAUDE.md #31, ported: this list scrolls the WINDOW, so
  // one offset keyed on the full URL is the whole story. Back onto it lands
  // where the reader left, not where the browser guessed.
  useListScrollRestoration();
  const isMobile = useIsMobile();
  const identity = useIdentity();
  const inbox = useUnifiedInbox();
  const data = inbox.data;

  // No per-repo `ReviewSummaryPr` join available here (that would mean
  // fan-out fetches across every configured repo just to color a dot) —
  // `joinInboxRows(rows, [])` is the SAME safe degrade `lib/reviewInbox.ts`
  // already documents for a missing join: every row still renders, just
  // `hollow`/`riskScore: null` instead of a colored risk dot.
  const reviewRows = joinInboxRows(data?.reviews ?? [], []);
  const reviewGroups = groupByRepo(reviewRows);
  const badge = data ? computeInboxBadge(data) : null;
  const counts = data ? inboxCounts(data) : null;

  return (
    <main className="kbc-inboxpage kbc-page" id="main">
      <PageHeader
        size="title"
        title={
          <>
            Inbox
            {badge !== null && badge > 0 && (
              <span className="kbc-inboxpage__badge" data-kbc-inbox-badge>
                {badge}
              </span>
            )}
          </>
        }
        actions={
          isMobile ? (
            // PH2-CSHELL — a 44 px icon cell, spinning while it fetches.
            <button
              type="button"
              className={"kbc-inboxpage__refresh kbc-inboxpage__refresh--cell" + (inbox.isFetching ? " is-spinning" : "")}
              onClick={() => void inbox.refetch()}
              disabled={inbox.isFetching}
              aria-label={inbox.isFetching ? "Refreshing inbox" : "Refresh inbox"}
              title="Refresh"
              data-kbc-inbox-refresh
            >
              <Icon.Refresh aria-hidden />
            </button>
          ) : (
            <InboxRefreshIcon fetching={inbox.isFetching} onClick={() => void inbox.refetch()} />
          )
        }
      />

      {inbox.error && (
        <LoadFailed
          what="the inbox"
          error={inbox.error}
          onRetry={() => void inbox.refetch()}
          stale={data !== undefined}
        />
      )}
      {inbox.isLoading ? (
        <LoadingRows rows={8} rowHeight="44px" label="Loading the inbox" />
      ) : !data ? null : (
        <>
          <section className="kbc-inbox" data-kbc-inbox-reviews>
            <h2 className="kbc-inbox__title kbc-section-label">Reviews awaiting you</h2>
            {reviewRows.length === 0 ? (
              <LaneEmpty>No review waits for you.</LaneEmpty>
            ) : (
              reviewGroups.map((g) => (
                <div key={g.repo} className="kbc-inboxpage__repo-group" data-kbc-inbox-repo-group={g.repo}>
                  <h3 className="kbc-inboxpage__repo-label">{g.repo}</h3>
                  <InboxList repo={g.repo} rows={g.rows} />
                </div>
              ))
            )}
            <LaneCut shown={data.reviews.length} total={counts?.reviews} />
          </section>

          <section className="kbc-inbox" data-kbc-inbox-annotations>
            <h2 className="kbc-inbox__title kbc-section-label">Open questions in working trees</h2>
            {data.annotations.length === 0 ? (
              <LaneEmpty>No open questions.</LaneEmpty>
            ) : (
              <ul className="kbc-inboxpage__ann-list" data-kbc-inbox-ann-list>
                {data.annotations.map((row) => (
                  <AnnotationRow key={row.id} row={row} />
                ))}
              </ul>
            )}
            <LaneCut shown={data.annotations.length} total={counts?.annotations} />
          </section>

          <KbSection kbBase={kbLinkBase(identity.data?.kb_public_url)} kb={data.kb} />
        </>
      )}
    </main>
  );
}

/// Says that a lane is longer than its list.
function LaneCut({ shown, total = shown }: { shown: number; total?: number }) {
  if (total <= shown) return null;
  return (
    <p className="kbc-inboxpage__kb-caption" data-kbc-inbox-cut>
      showing first {shown} of {total}
    </p>
  );
}

function AnnotationRow({ row }: { row: UnifiedInboxAnnotationRow }) {
  return (
    <li className="kbc-inboxpage__ann-row" data-kbc-inbox-ann-row={row.id}>
      <Link to={annotationReaderUrl(row)} className="kbc-inboxpage__ann-link" data-kbc-inbox-ann-link={row.id}>
        <span className="kbc-inboxpage__ann-intent" data-kbc-inbox-ann-intent={row.intent}>
          {row.intent}
        </span>
        <span
          className="kbc-inboxpage__ann-loc"
          title={`${row.repo} · ${row.path}${row.line != null ? `:${row.line}` : ""}`}
        >
          {row.repo}
          <span aria-hidden="true">·</span>
          {row.path}
          {row.line != null && <span aria-hidden="true">:{row.line}</span>}
        </span>
        <span className="kbc-inboxpage__ann-excerpt" title={row.excerpt}>
          {row.excerpt}
        </span>
        <span className="kbc-inboxpage__ann-meta">
          {row.author}
          {row.reply_count > 0 && (
            <span>
              {row.reply_count} repl{row.reply_count === 1 ? "y" : "ies"}
            </span>
          )}
          <span title={new Date(row.updated_at * 1000).toLocaleString()}>{relativeTime(row.updated_at)}</span>
        </span>
      </Link>
    </li>
  );
}

function KbSection({
  kbBase,
  kb,
}: {
  /// `null` = the daemon has no public kb URL: titles are plain text.
  kbBase: string | null;
  kb: NonNullable<ReturnType<typeof useUnifiedInbox>["data"]>["kb"];
}) {
  const state = kbLaneState(kb);
  // PH2-CSHELL — the old loopback-URL fallback for a missing base is gone:
  // a loopback link is dead on a phone and wrong on any non-local deployment.
  // With no `kb_public_url` (absent OR the explicit empty string a disabled
  // `[kb_daemon]` sends) the row title renders as text, never a link.
  const base = kbBase;

  return (
    <section className="kbc-inbox" data-kbc-inbox-kb>
      <h2 className="kbc-inbox__title kbc-section-label">From kb</h2>
      {state.kind === "unavailable" ? (
        <p className="kbc-inboxpage__kb-reason" data-kbc-inbox-kb-reason={state.reason}>
          {state.label}
        </p>
      ) : (
        <>
          <KbDeskList base={base} desk={kb.desk} />
          <KbCommentsList base={base} comments={kb.comments} />
        </>
      )}
    </section>
  );
}

function KbDeskList({ base, desk }: { base: string | null; desk: NonNullable<ReturnType<typeof useUnifiedInbox>["data"]>["kb"]["desk"] }) {
  if (!desk || desk.items.length === 0) {
    return <LaneEmpty>The kb desk is empty.</LaneEmpty>;
  }
  const caption = truncationCaption(desk.truncated);
  return (
    <div className="kbc-inboxpage__kb-sub" data-kbc-inbox-kb-desk>
      <h3 className="kbc-inboxpage__kb-sub-title">
        Desk
        <span className="kbc-inboxpage__kb-count">{desk.attention}</span>
      </h3>
      <ul className="kbc-inboxpage__kb-list" data-kbc-inbox-kb-desk-list>
        {desk.items.map((item, i) => {
          const kbName = typeof item.kb === "string" ? item.kb : "";
          const rel = typeof item.source_relative === "string" ? item.source_relative : null;
          const title = typeof item.title === "string" ? item.title : (rel ?? "(untitled)");
          const key = typeof item.id === "string" ? item.id : `${kbName}-${i}`;
          const href = base && kbName && rel ? kbArtifactUrl(base, kbName, rel) : null;
          return (
            <li key={key} className="kbc-inboxpage__kb-row" data-kbc-inbox-kb-desk-row={key}>
              <KbRowTitle title={title} href={href} linkKey={key} />
              {typeof item.updated_unix === "number" && (
                <span className="kbc-inboxpage__kb-fact" title={new Date(item.updated_unix * 1000).toLocaleString()}>
                  {relativeTime(item.updated_unix)}
                </span>
              )}
              {typeof item.comments_open === "number" && item.comments_open > 0 && (
                <span className="kbc-inboxpage__kb-fact">{item.comments_open} open</span>
              )}
            </li>
          );
        })}
      </ul>
      {caption && (
        <p className="kbc-inboxpage__kb-caption" data-kbc-inbox-kb-desk-truncated>
          {caption}
        </p>
      )}
    </div>
  );
}

function KbRowTitle({ title, href, linkKey }: { title: string; href: string | null; linkKey: string }) {
  if (!href) {
    return (
      <span className="kbc-inboxpage__kb-title" title={title}>
        <span className="kbc-inboxpage__kb-titletext">{title}</span>
      </span>
    );
  }
  return (
    <a
      className="kbc-inboxpage__kb-title"
      href={href}
      target="_blank"
      rel="noreferrer"
      title={title}
      data-kbc-inbox-kb-link={linkKey}
    >
      <span className="kbc-inboxpage__kb-titletext">{title}</span>
      <Icon.External width={11} height={11} aria-hidden />
    </a>
  );
}

function KbCommentsList({
  base,
  comments,
}: {
  base: string | null;
  comments: NonNullable<ReturnType<typeof useUnifiedInbox>["data"]>["kb"]["comments"];
}) {
  if (!comments || comments.items.length === 0) {
    return <LaneEmpty>No open comments in kb.</LaneEmpty>;
  }
  const caption = truncationCaption(comments.truncated);
  return (
    <div className="kbc-inboxpage__kb-sub" data-kbc-inbox-kb-comments>
      <h3 className="kbc-inboxpage__kb-sub-title">
        Open comments
        <span className="kbc-inboxpage__kb-count">{comments.total_open}</span>
      </h3>
      <ul className="kbc-inboxpage__kb-list" data-kbc-inbox-kb-comments-list>
        {comments.items.map((item, i) => {
          const kbName = typeof item.kb === "string" ? item.kb : "";
          const rel = typeof item.source_relative === "string" ? item.source_relative : null;
          const title = typeof item.title === "string" ? item.title : (rel ?? "(untitled)");
          const key = typeof item.comment_id === "string" ? item.comment_id : `${kbName}-${i}`;
          const href = base && kbName && rel ? kbCommentUrl(base, kbName, rel) : null;
          return (
            <li key={key} className="kbc-inboxpage__kb-row" data-kbc-inbox-kb-comments-row={key}>
              <KbRowTitle title={title} href={href} linkKey={key} />
              {typeof item.excerpt === "string" && item.excerpt && (
                <span className="kbc-inboxpage__kb-excerpt" title={item.excerpt}>
                  {item.excerpt}
                </span>
              )}
              {typeof item.author === "string" && <span className="kbc-inboxpage__kb-fact">{item.author}</span>}
              {typeof item.updated_at === "number" && (
                <span className="kbc-inboxpage__kb-fact" title={new Date(item.updated_at * 1000).toLocaleString()}>
                  {relativeTime(item.updated_at)}
                </span>
              )}
            </li>
          );
        })}
      </ul>
      {caption && (
        <p className="kbc-inboxpage__kb-caption" data-kbc-inbox-kb-comments-truncated>
          {caption}
        </p>
      )}
    </div>
  );
}
