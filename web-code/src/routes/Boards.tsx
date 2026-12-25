// `/r/{repo}/~boards` — the kbc-canvas/1 board list (V74-L2, D10).
//
// **How this coexists with `~canvas`.** V3.4-C2's working-set canvas is a
// DIFFERENT thing that happens to share a word: a `canvas_sets` row whose
// payload is opaque by contract, holding free-form symbol fragments a human
// dragged into place. `boards/mod.rs` froze it beside kbc-canvas/1 rather than
// migrating it ("the `/api/usages` → `/api/usages/2` treatment"), because a
// board must be re-resolvable and an opaque payload cannot be. So the two stay
// two: this page owns `~boards`, `routes/Canvas.tsx` still owns `~canvas`
// unchanged, and the ONE place they meet is the "Legacy" section at the bottom
// of this list — one link, captioned with what the difference is. Neither page
// links into the other's data, and nothing was migrated.
//
// Every count in a row is the daemon's (`BoardSummary`), and the sweep summary
// is fetched only when asked (`useBoardSweep`'s `enabled`), because a sweep
// executes every query card on every board.

import { useEffect, useState } from "react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import LoadFailed from "../components/LoadFailed";
import MetaLine from "../components/MetaLine";
import PageHeader from "../components/PageHeader";
import { useBoardSweep, useBoards } from "../hooks/useBoards";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { boardHref, parseBoardsStatus } from "../lib/boardsUrl";
import { boardsPageUrl, canvasPageUrl, mergeCurrentSearch } from "../lib/codeUrl";
import { relativeTime } from "../lib/format";
import { LoadingRows } from "@kb/ui/LoadingRows";
import "../styles/boards.css";

export default function Boards() {
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const [params] = useSearchParams();
  const navigate = useNavigate();
  const boards = useBoards(repo);
  const statuses = boards.data?.statuses_available ?? [];
  const status = parseBoardsStatus(params.get("status"), statuses);
  const filtered = useBoards(repo, status);

  // V76-R4d.2 — the select flavour of the round-2 checkbox fix: react-router
  // 7 wraps every navigation state update in React.startTransition (no
  // opt-out), so a controlled `value=` bound DIRECTLY to a search param
  // stays at the last committed render's value until the transition lands
  // (React's restoreControlledState snaps the DOM node back right after the
  // change event). LOCAL OPTIMISTIC state flips the select on the same tick
  // and reconciles with the URL in the effect below. The list QUERY keeps
  // reading the URL — the URL stays the source of truth for data; only the
  // select's own value rendering is optimistic.
  const [statusOptimistic, setStatusOptimistic] = useState(status);
  useEffect(() => {
    setStatusOptimistic(status);
  }, [status]);
  const [sweeping, setSweeping] = useState(false);
  const sweep = useBoardSweep(repo, undefined, sweeping);

  const list = (status ? filtered.data : boards.data)?.boards ?? [];
  const query = status ? filtered : boards;

  return (
    <main className="kbc-boards" id="main" data-kbc-boards>
      <PageHeader
        title={`Boards — ${repo}`}
        lede="Pinned places in the code, with your notes. A card always shows the code as it is now."
        actions={
          <div className="kbc-boards__controls">
            <label>
              <span>Status</span>
              <select
                value={statusOptimistic ?? ""}
                onChange={(e) => {
                  setStatusOptimistic(e.target.value || null);
                  // V76-R4d.3 — merge onto the CURRENT location at call time,
                  // never the render-time snapshot (deferred v7 commits).
                  const value = e.target.value;
                  navigate(
                    {
                      search: mergeCurrentSearch((next) => {
                        if (value) next.set("status", value);
                        else next.delete("status");
                      }),
                    },
                    { replace: true },
                  );
                }}
                aria-label="filter by status"
                data-kbc-boards-status
              >
                <option value="">every status</option>
                {statuses.map((s) => (
                  <option key={s} value={s}>
                    {s}
                  </option>
                ))}
              </select>
            </label>
            <button
              type="button"
              onClick={() => setSweeping((v) => !v)}
              data-kbc-boards-sweep
              title="Look at every card of every board and list the ones whose code moved or is gone. Changes nothing."
            >
              <Icon.Refresh /> {sweeping ? "Hide drift" : "Check drift"}
            </button>
          </div>
        }
      />

      {sweeping && (
        <section className="kbc-boards__sweep" data-kbc-boards-sweep-panel>
          {sweep.isLoading ? (
            <p role="status">Checking every card of every board. This takes a moment.</p>
          ) : sweep.error ? (
            <LoadFailed what="the drift check" error={sweep.error} onRetry={() => void sweep.refetch()} />
          ) : sweep.data ? (
            <>
              <p data-kbc-boards-sweep-summary>
                {sweep.data.checked} board{sweep.data.checked === 1 ? "" : "s"} checked:{" "}
                {sweep.data.drifted ? "drift found" : "no drift"}
              </p>
              <ul>
                {sweep.data.boards
                  .filter((b) => b.drifted)
                  .map((b) => (
                    <li key={b.slug} data-kbc-boards-sweep-row={b.slug}>
                      <Link to={boardHref(repo, b.slug)}>{b.title}</Link>: {b.orphans} orphan
                      {b.orphans === 1 ? "" : "s"} · {b.carried} carried · {b.query_deltas} query
                      delta{b.query_deltas === 1 ? "" : "s"} · {b.stale_pins} stale pin
                      {b.stale_pins === 1 ? "" : "s"}
                    </li>
                  ))}
              </ul>
            </>
          ) : null}
        </section>
      )}

      {query.error && (
        <LoadFailed
          what="the boards"
          error={query.error}
          onRetry={() => void query.refetch()}
          stale={query.data !== undefined}
        />
      )}
      {query.isLoading ? (
        <LoadingRows rows={5} rowHeight="38px" label="Loading the boards" />
      ) : !query.data ? null : list.length === 0 && status ? (
        <EmptyState
          icon={<Icon.Grid />}
          title={`No ${status} boards`}
          hint="Boards with another status are hidden by the filter."
          action={{ label: "Show every status", to: boardsPageUrl(repo) }}
        />
      ) : list.length === 0 ? (
        <EmptyState
          icon={<Icon.Grid />}
          title="No boards yet"
          hint="A board starts with its first card: in the reader, press . on a line and pick “New board…”."
        />
      ) : (
        <ul className="kbc-boards__list" data-kbc-boards-list>
          {list.map((b) => (
            <li className="kbc-boards__row" key={b.slug} data-kbc-boards-row={b.slug}>
              <Link className="kbc-boards__row-name" to={boardHref(repo, b.slug)} data-kbc-boards-row-link={b.slug}>
                {b.title}
              </Link>
              <span
                className={`kbc-boards__status kbc-boards__status--${b.status}`}
                data-kbc-boards-row-status={b.status}
              >
                {b.status}
              </span>
              <MetaLine
                className="kbc-boards__row-meta"
                items={[
                  `${b.nodes} node${b.nodes === 1 ? "" : "s"}`,
                  `${b.edges} edge${b.edges === 1 ? "" : "s"}`,
                  `${b.steps} step${b.steps === 1 ? "" : "s"}`,
                  `rev ${b.revision}`,
                  `updated ${relativeTime(b.updated_unix)}`,
                ]}
              />
            </li>
          ))}
        </ul>
      )}

      {/* Below the list, so not before the list is there: it would be pushed
          down by it. */}
      {!query.isLoading && (
        <footer className="kbc-boards__legacy" data-kbc-boards-legacy>
          <h2>Older canvas</h2>
          <p>
            <Link to={canvasPageUrl(repo)} data-kbc-boards-legacy-link>
              Canvas
            </Link>{" "}
            is a free surface for symbols. It is kept apart: boards do not show up there, nor its symbols here.
          </p>
        </footer>
      )}
    </main>
  );
}
