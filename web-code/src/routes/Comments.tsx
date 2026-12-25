import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import type { CommentOut } from "../api/types";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import LoadFailed from "../components/LoadFailed";
import MetaLine from "../components/MetaLine";
import PageHeader from "../components/PageHeader";
import { useComments, useCommentsSummary } from "../hooks/useComments";
import { useRowKeys, type RowKeyProps } from "../hooks/useRowKeys";
import { readerUrl } from "../lib/breadcrumbs";
import {
  ACTIONABLE_STATES,
  dashboardQueryParams,
  freshnessCaption,
  settledPrefix,
  type CommentsDashboardFilters,
} from "../lib/comments";
import { formatCount } from "../lib/format";
import "../styles/comments.css";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";

const KIND_LABELS: Record<string, string> = {
  doc: "Doc",
  annotation: "Annotation",
  directive: "Directive",
  section: "Section",
  licence: "Licence",
  generated: "Generated",
  commented_code: "Commented-out code",
  prose: "Prose",
};

const STATE_LABELS: Record<string, string> = {
  drifted: "Drifted docs",
  aged: "Aged annotations",
  unreasoned: "Unreasoned suppressions",
  unknown: "Unknown",
  fresh: "Fresh",
  none: "No state",
};

/// What a section's title means, in one line under it.
const STATE_HINTS: Record<string, string> = {
  drifted: "The code changed after the comment that describes it.",
  aged: "TODO, FIXME and other notes that have stood for a long time.",
  unreasoned: "A check is switched off here, and nothing says why.",
};

const PAGE_LIMIT_STEP = 100;
const MAX_LIMIT = 500;

function CommentRow({
  repo,
  c,
  showState,
  keys,
}: {
  repo: string;
  c: CommentOut;
  /// Off where the section's own title already says it on every row.
  showState: boolean;
  keys: RowKeyProps;
}) {
  const caption = freshnessCaption(c.state);
  return (
    <li className="kbc-comments-dash__row" data-kbc-comments-dash-row>
      <Link
        to={readerUrl(repo, c.path, undefined, c.line_start)}
        className="kbc-comments-dash__link"
        title={!showState && caption ? caption : undefined}
        {...keys}
      >
        <span className="kbc-comments-dash__kind" data-kbc-comment-kind={c.kind}>
          {KIND_LABELS[c.kind] ?? c.kind}
        </span>
        {c.keyword && <span className="kbc-comments-dash__keyword">{c.keyword}</span>}
        <span className="kbc-comments-dash__path">
          {c.path}:{c.line_start}
        </span>
        <span className="kbc-comments-dash__text" title={c.text}>
          {c.text}
        </span>
      </Link>
      {showState && c.state.state !== "none" && (
        <span
          className={`kbc-comments-dash__state kbc-comments-dash__state--${c.state.state}`}
          title={caption}
          data-kbc-comments-dash-state={c.state.state}
        >
          {c.state.state}
        </span>
      )}
    </li>
  );
}

/// One list of comments: a single tab stop, the arrows walk its rows.
function CommentList({ repo, rows, showState }: { repo: string; rows: CommentOut[]; showState: boolean }) {
  const ids = rows.map((c) => `${c.path}:${c.line_start}:${c.kind}`);
  const { listProps, rowProps } = useRowKeys(ids);
  return (
    <ul className="kbc-comments-dash__list" {...listProps}>
      {rows.map((c, i) => (
        <CommentRow key={ids[i]} repo={repo} c={c} showState={showState} keys={rowProps(ids[i])} />
      ))}
    </ul>
  );
}

/// One ACTIONABLE lane's section, given its OWN already-fetched
/// `GET /api/comments?state=<lane>` result — fetched by the PARENT (three
/// sibling `useComments` calls, one per `ACTIONABLE_STATES` entry) rather
/// than by this component, so the parent can also compute "are all three
/// lanes genuinely empty" from the SAME real data (never `GET /api/
/// comments/summary`'s `by_state`, which covers only `aged`/`unreasoned` —
/// `drifted` needs `git blame` and is deliberately absent from it, so it
/// can never answer "is there anything actionable" on its own).
function ActionableSection({
  repo,
  state,
  query,
}: {
  repo: string;
  state: string;
  query: ReturnType<typeof useComments>;
}) {
  const rows = query.data?.comments ?? [];
  // Checked before "empty": a lane that failed must never read as a lane with
  // nothing in it.
  if (query.error) {
    return (
      <section className="kbc-comments-dash__section" data-kbc-comments-dash-section={state}>
        <h2>{STATE_LABELS[state] ?? state}</h2>
        <LoadFailed
          what="these comments"
          error={query.error}
          onRetry={() => void query.refetch()}
          stale={rows.length > 0}
          headingLevel={3}
        />
        {rows.length > 0 && <CommentList repo={repo} rows={rows} showState={false} />}
      </section>
    );
  }
  if (rows.length === 0) return null;
  return (
    <section className="kbc-comments-dash__section" data-kbc-comments-dash-section={state}>
      <h2>
        {STATE_LABELS[state] ?? state}{" "}
        <span className="kbc-comments-dash__count">{formatCount(query.data?.total ?? rows.length)}</span>
      </h2>
      <p className="kbc-comments-dash__muted">
        {STATE_HINTS[state]}
        {query.data?.truncated && (
          <span data-kbc-comments-dash-truncated={state}>
            {" "}
            Showing {formatCount(rows.length)} of {formatCount(query.data.total)}.
          </span>
        )}
      </p>
      <CommentList repo={repo} rows={rows} showState={false} />
    </section>
  );
}

/// V72-J2 (D8) — `/r/:repo/~comments`: comments/1's dashboard. DEFAULT is
/// the actionable slice (drifted docs · aged annotations · unreasoned
/// directives, `ACTIONABLE_STATES` — the exact three lanes `kb-code
/// comments audit` prints), each its own server-paged section with a true
/// total. Facet chips (kind, keyword, path prefix) narrow every lane's
/// server query at once; "show everything" swaps to ONE unfiltered,
/// server-paged list. `~todos` (unchanged) links forward to this page as
/// the richer, kind-aware replacement.
export default function Comments() {
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const [showEverything, setShowEverything] = useState(false);
  const [filters, setFilters] = useState<CommentsDashboardFilters>({
    kind: null,
    keyword: null,
    state: null,
    pathPrefix: null,
  });
  const [pathInput, setPathInput] = useState("");
  const [limit, setLimit] = useState(PAGE_LIMIT_STEP);

  const summary = useCommentsSummary(repo);

  const kindChips = useMemo(() => {
    const entries = Object.entries(summary.data?.by_kind ?? {});
    return entries.sort((a, b) => b[1] - a[1]);
  }, [summary.data]);
  const keywordChips = useMemo(() => {
    const entries = Object.entries(summary.data?.by_keyword ?? {});
    return entries.sort((a, b) => b[1] - a[1]);
  }, [summary.data]);

  const everythingQuery = useComments(
    showEverything ? dashboardQueryParams(repo, filters, filters.state, limit) : undefined,
  );

  // The three ACTIONABLE lanes — three EXPLICIT `useComments` calls (never a
  // `.map()` over `ACTIONABLE_STATES`, which would call a hook from inside a
  // loop) so the sections below render off ALREADY-FETCHED data and this
  // component can compute "are all three lanes genuinely empty" from that
  // SAME real data — never from `GET /api/comments/summary`'s `by_state`,
  // which excludes `drifted` entirely (it needs `git blame`, per that
  // route's own doc) and so can never answer that question on its own.
  const driftedQuery = useComments(
    showEverything ? undefined : dashboardQueryParams(repo, filters, "drifted", limit),
  );
  const agedQuery = useComments(
    showEverything ? undefined : dashboardQueryParams(repo, filters, "aged", limit),
  );
  const unreasonedQuery = useComments(
    showEverything ? undefined : dashboardQueryParams(repo, filters, "unreasoned", limit),
  );
  const actionableQueries: Record<string, ReturnType<typeof useComments>> = {
    drifted: driftedQuery,
    aged: agedQuery,
    unreasoned: unreasonedQuery,
  };
  // Drawn from the top down: a section that lands late (`drifted` runs `git
  // blame`) may not push one that is already being read.
  const lanesReady = settledPrefix(ACTIONABLE_STATES.map((s) => !actionableQueries[s].isLoading));
  const actionableAllEmpty =
    lanesReady === ACTIONABLE_STATES.length &&
    ACTIONABLE_STATES.every((s) => actionableQueries[s].data?.comments.length === 0);

  function applyPathPrefix() {
    setFilters((f) => ({ ...f, pathPrefix: pathInput.trim() || null }));
  }

  return (
    <main className="kbc-comments-dash" id="main" data-kbc-comments-dash>
      <PageHeader
        title={`Comments — ${repo}`}
        lede="Comments that need a look: outdated docs, old notes, and checks switched off without a reason."
      />
      <MetaLine
        className="kbc-comments-dash__bounds"
        items={[
          summary.data ? (
            <span title={summary.data.state_basis.excluded_reason}>
              {formatCount(summary.data.total)} comments indexed
            </span>
          ) : summary.isLoading ? (
            <span aria-hidden="true">{"\u00a0"}</span>
          ) : null,
        ]}
      />
      {summary.isLoading ? (
        // The filter chips are built from this answer and stand above the
        // lists: lists drawn before them would jump when they arrive.
        <LoadingRows rows={8} rowHeight="38px" label="Loading comments" />
      ) : (
        <>
          {summary.error && (
            <LoadFailed
              what="the comment counts"
              error={summary.error}
              onRetry={() => void summary.refetch()}
              stale={summary.data !== undefined}
            />
          )}

          <div className="kbc-comments-dash__filters">
            <div className="kbc-comments-dash__chipgroup">
              <span className="kbc-comments-dash__chipgroup-label">Kind</span>
              <div className="kbc-comments-dash__chips" role="group" aria-label="kind filter">
                <button
                  type="button"
                  className={"kbc-comments-dash__chip" + (filters.kind === null ? " is-on" : "")}
                  onClick={() => setFilters((f) => ({ ...f, kind: null }))}
                  data-kbc-comments-dash-chip="kind-all"
                >
                  All kinds
                </button>
                {kindChips.map(([kind, count]) => (
                  <button
                    key={kind}
                    type="button"
                    className={"kbc-comments-dash__chip" + (filters.kind === kind ? " is-on" : "")}
                    onClick={() => setFilters((f) => ({ ...f, kind: f.kind === kind ? null : kind }))}
                    data-kbc-comments-dash-chip={`kind-${kind}`}
                  >
                    {KIND_LABELS[kind] ?? kind}
                    <span className="kbc-comments-dash__chip-n">{formatCount(count)}</span>
                  </button>
                ))}
              </div>
            </div>
            {keywordChips.length > 0 && (
              <div className="kbc-comments-dash__chipgroup">
                <span className="kbc-comments-dash__chipgroup-label">Keyword</span>
                <div className="kbc-comments-dash__chips" role="group" aria-label="keyword filter">
                  <button
                    type="button"
                    className={"kbc-comments-dash__chip" + (filters.keyword === null ? " is-on" : "")}
                    onClick={() => setFilters((f) => ({ ...f, keyword: null }))}
                    data-kbc-comments-dash-chip="keyword-all"
                  >
                    All keywords
                  </button>
                  {keywordChips.map(([kw, count]) => (
                    <button
                      key={kw}
                      type="button"
                      className={"kbc-comments-dash__chip" + (filters.keyword === kw ? " is-on" : "")}
                      onClick={() => setFilters((f) => ({ ...f, keyword: f.keyword === kw ? null : kw }))}
                      data-kbc-comments-dash-chip={`keyword-${kw}`}
                    >
                      {kw}
                      <span className="kbc-comments-dash__chip-n">{formatCount(count)}</span>
                    </button>
                  ))}
                </div>
              </div>
            )}
            <div className="kbc-comments-dash__row2">
              <input
                className="kbc-comments-dash__search"
                type="search"
                value={pathInput}
                onChange={(e) => setPathInput(e.target.value)}
                onBlur={applyPathPrefix}
                onKeyDown={(e) => {
                  if (e.key === "Enter") applyPathPrefix();
                }}
                placeholder="Only files under this path…"
                aria-label="path prefix filter"
                data-kbc-comments-dash-path
              />
              <label className="kbc-comments-dash__toggle">
                <input
                  type="checkbox"
                  checked={showEverything}
                  onChange={(e) => setShowEverything(e.target.checked)}
                  data-kbc-comments-dash-show-everything
                />
                Show everything
              </label>
              {showEverything && (
                <select
                  className="kbc-comments-dash__state-select"
                  value={filters.state ?? ""}
                  onChange={(e) => setFilters((f) => ({ ...f, state: e.target.value || null }))}
                  aria-label="state filter"
                  data-kbc-comments-dash-state-select
                >
                  <option value="">Any state</option>
                  {["drifted", "aged", "unreasoned", "unknown", "fresh", "none"].map((s) => (
                    <option key={s} value={s}>
                      {STATE_LABELS[s] ?? s}
                    </option>
                  ))}
                </select>
              )}
            </div>
          </div>

          {!showEverything && (
            <div className="kbc-comments-dash__sections">
              {ACTIONABLE_STATES.slice(0, lanesReady).map((state) => (
                <ActionableSection key={state} repo={repo} state={state} query={actionableQueries[state]} />
              ))}
              {lanesReady < ACTIONABLE_STATES.length && (
                <LoadingRows rows={6} rowHeight="38px" label="Loading comments" />
              )}
              {actionableAllEmpty && (
                <EmptyState
                  icon={<Icon.Comment />}
                  title="Nothing needs a look"
                  hint="No outdated docs, old notes or unexplained suppressions match these filters. “Show everything” lists all comments."
                />
              )}
            </div>
          )}

          {showEverything && (
            <div className="kbc-comments-dash__sections" data-kbc-comments-dash-everything>
              {everythingQuery.isLoading && <LoadingRows rows={12} rowHeight="38px" label="Loading comments" />}
              {everythingQuery.error && (
                <LoadFailed
                  what="the comments"
                  error={everythingQuery.error}
                  onRetry={() => void everythingQuery.refetch()}
                  stale={everythingQuery.data !== undefined}
                />
              )}
              {everythingQuery.data && everythingQuery.data.comments.length === 0 && (
                <EmptyState icon={<Icon.Comment />} title="No comments" hint="Nothing matches the current filters." />
              )}
              {everythingQuery.data && everythingQuery.data.comments.length > 0 && (
                <>
                  <p className="kbc-comments-dash__muted">
                    Showing {formatCount(everythingQuery.data.comments.length)} of{" "}
                    {formatCount(everythingQuery.data.total)}.
                    {everythingQuery.data.scan.truncated && " Only part of the index was read for this state filter."}
                  </p>
                  {(everythingQuery.data.notes ?? []).map((n) => (
                    <p key={n} className="kbc-comments-dash__note">
                      {n}
                    </p>
                  ))}
                  <CommentList repo={repo} rows={everythingQuery.data.comments} showState />
                  {everythingQuery.data.truncated && (
                    <button
                      type="button"
                      className="kbc-comments-dash__more"
                      disabled={limit >= MAX_LIMIT}
                      onClick={() => setLimit((l) => Math.min(MAX_LIMIT, l + PAGE_LIMIT_STEP))}
                      data-kbc-comments-dash-more
                    >
                      Show more
                    </button>
                  )}
                </>
              )}
            </div>
          )}
        </>
      )}
    </main>
  );
}
