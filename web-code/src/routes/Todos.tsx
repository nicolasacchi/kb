import { useMemo, useState } from "react";
import { Link, useParams } from "react-router";
import type { TodoItem } from "../api/types";
import EmptyState from "../components/EmptyState";
import { Icon } from "../components/iconSet";
import LoadFailed from "../components/LoadFailed";
import PageHeader from "../components/PageHeader";
import { useRowKeys } from "../hooks/useRowKeys";
import { useScopes } from "../hooks/useScopes";
import { useTodos } from "../hooks/useTodos";
import { readerUrl } from "../lib/breadcrumbs";
import { commentsUrl } from "../lib/codeUrl";
import { formatCount } from "../lib/format";
import { speedFilterItems } from "../lib/speedSearch";
import "../styles/todos.css";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";

/// Group items by path, preserving first-seen path order.
function groupByPath(items: TodoItem[]): { path: string; items: TodoItem[] }[] {
  const map = new Map<string, TodoItem[]>();
  const order: string[] = [];
  for (const it of items) {
    if (!map.has(it.path)) {
      map.set(it.path, []);
      order.push(it.path);
    }
    map.get(it.path)!.push(it);
  }
  return order.map((path) => ({ path, items: map.get(path)! }));
}

function itemId(it: TodoItem): string {
  return `${it.path}:${it.line}:${it.marker}:${it.text.slice(0, 24)}`;
}

/// Phase N — `/r/:repo/~todos`: TODO/FIXME/… index with marker chips,
/// scope filter, speed-search, and collapsible per-file groups.
export default function Todos() {
  // V70-A6 — root CLAUDE.md #31, ported: this list scrolls the WINDOW, so
  // one offset keyed on the full URL is the whole story. Back onto it lands
  // where the reader left, not where the browser guessed.
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const [marker, setMarker] = useState<string | null>(null);
  const [scope, setScope] = useState<string>("");
  const [filter, setFilter] = useState("");
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});

  const scopesQ = useScopes();
  const scopeNames = useMemo(
    () => Object.keys(scopesQ.data?.scopes ?? {}).sort(),
    [scopesQ.data],
  );

  const todos = useTodos({
    repo,
    marker: marker ?? undefined,
    scope: scope || undefined,
  });

  // Unfiltered fetch for deriving chip set from data (not hardcoded counts).
  const allTodos = useTodos({ repo });

  const markerChips = useMemo(() => {
    const counts = new Map<string, number>();
    for (const it of allTodos.data?.items ?? []) {
      counts.set(it.marker, (counts.get(it.marker) ?? 0) + 1);
    }
    // Stable display order for known markers, then any extras alpha.
    const preferred = ["TODO", "FIXME", "HACK", "XXX", "BUG"];
    const keys = [...counts.keys()].sort((a, b) => {
      const ia = preferred.indexOf(a);
      const ib = preferred.indexOf(b);
      if (ia >= 0 && ib >= 0) return ia - ib;
      if (ia >= 0) return -1;
      if (ib >= 0) return 1;
      return a.localeCompare(b);
    });
    return keys.map((m) => ({ marker: m, count: counts.get(m)! }));
  }, [allTodos.data]);

  const filtered = useMemo(() => {
    const items = todos.data?.items ?? [];
    if (filter.trim() === "") return items;
    return speedFilterItems(items, filter, (it) => `${it.path} ${it.text} ${it.marker}`).map(
      (h) => h.item,
    );
  }, [todos.data, filter]);

  const groups = useMemo(() => groupByPath(filtered), [filtered]);

  // One tab stop for the whole list: file heads and rows, as drawn.
  const { listProps, rowProps } = useRowKeys(
    groups.flatMap((g) => [`file:${g.path}`, ...(collapsed[g.path] ? [] : g.items.map(itemId))]),
  );

  function toggleGroup(path: string) {
    setCollapsed((c) => ({ ...c, [path]: !c[path] }));
  }

  return (
    <main className="kbc-todos" id="main" data-kbc-todos>
      <PageHeader title={`TODOs — ${repo}`} lede="Every TODO, FIXME and similar mark in the code, by file." />
      {/* V72-J2 (D8) — this page keeps its own URL and wire, but comments/1's `~comments`
          dashboard is now the richer, kind-aware surface: it covers the
          same TODO-family rows PLUS docs/directives/sections/… with a
          per-row drift/aged/unreasoned state and the claim → annotation
          bridge. A link, not a redirect — an existing bookmark to this
          page never breaks. */}
      <p className="kbc-todos__hint" data-kbc-todos-comments-link>
        <Link to={commentsUrl(repo)}>Comments</Link> shows every kind of comment, and which ones are old or outdated.
      </p>

      <div className="kbc-todos__filters">
        <div className="kbc-todos__chipgroup">
          <span className="kbc-todos__chipgroup-label">Marker</span>
          <div className="kbc-todos__chips" role="group" aria-label="marker filter">
            <button
              type="button"
              className={"kbc-todos__chip" + (marker === null ? " is-on" : "")}
              onClick={() => setMarker(null)}
              data-kbc-todos-chip="all"
            >
              All
              {allTodos.data && (
                <span className="kbc-todos__chip-n">{formatCount(allTodos.data.total)}</span>
              )}
            </button>
            {markerChips.map(({ marker: m, count }) => (
              <button
                key={m}
                type="button"
                className={"kbc-todos__chip" + (marker === m ? " is-on" : "")}
                onClick={() => setMarker((cur) => (cur === m ? null : m))}
                data-kbc-todos-chip={m}
              >
                {m}
                <span className="kbc-todos__chip-n">{formatCount(count)}</span>
              </button>
            ))}
          </div>
        </div>
        <div className="kbc-todos__row2">
          <input
            className="kbc-todos__search"
            type="search"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter path + text…"
            aria-label="filter todos"
            data-kbc-todos-filter
          />
          {/* Drawn at once, so the filter beside it keeps its width. */}
          {(scopeNames.length > 0 || scopesQ.isLoading) && (
            <select
              className="kbc-todos__scope"
              value={scope}
              onChange={(e) => setScope(e.target.value)}
              aria-label="scope filter"
              disabled={scopeNames.length === 0}
              data-kbc-todos-scope={scopeNames.length > 0 ? "" : undefined}
            >
              <option value="">All scopes</option>
              {scopeNames.map((name) => (
                <option key={`inc-${name}`} value={name}>
                  include: {name}
                </option>
              ))}
              {scopeNames.map((name) => (
                <option key={`exc-${name}`} value={`!${name}`}>
                  exclude: {name}
                </option>
              ))}
            </select>
          )}
        </div>
      </div>

      {todos.data?.truncated && (
        <p className="kbc-todos__caption" data-kbc-todos-truncated role="status">
          Showing {formatCount(todos.data.items.length)} of {formatCount(todos.data.total)}. A marker or a scope
          narrows the list.
        </p>
      )}
      {todos.isLoading && <LoadingRows rows={12} rowHeight="38px" label="Loading TODOs" />}
      {todos.error && (
        <LoadFailed
          what="the TODOs"
          error={todos.error}
          onRetry={() => void todos.refetch()}
          stale={todos.data !== undefined}
        />
      )}
      {!todos.isLoading && !todos.error && groups.length === 0 && (
        <EmptyState
          icon={<Icon.List />}
          title="No TODOs"
          hint={
            filter || marker || scope
              ? "Nothing matches the current filters."
              : "This repo has no TODO, FIXME or similar mark."
          }
        />
      )}

      <div className="kbc-todos__groups" {...listProps}>
        {groups.map((g) => {
          const isCollapsed = !!collapsed[g.path];
          return (
            <section key={g.path} className="kbc-todos__group" data-kbc-todos-group={g.path}>
              <button
                type="button"
                className="kbc-todos__group-head"
                onClick={() => toggleGroup(g.path)}
                aria-expanded={!isCollapsed}
                title={g.path}
                data-kbc-todos-group-toggle
                {...rowProps(`file:${g.path}`)}
              >
                <span className="kbc-todos__chev" aria-hidden>
                  <Icon.Chevron className={isCollapsed ? "kbc-twisty" : "kbc-twisty is-open"} />
                </span>
                <span className="kbc-todos__group-path">{g.path}</span>
                <span className="kbc-todos__group-n">{g.items.length}</span>
              </button>
              {!isCollapsed && (
                <ul className="kbc-todos__items">
                  {g.items.map((it) => (
                    <li key={itemId(it)}>
                      <Link
                        to={readerUrl(repo, it.path, undefined, it.line)}
                        className="kbc-todos__item"
                        data-kbc-todos-row
                        data-kbc-todos-line={it.line}
                        title={it.text}
                        {...rowProps(itemId(it))}
                      >
                        <span className="kbc-todos__marker" data-kbc-todos-marker={it.marker}>
                          {it.marker}
                        </span>
                        <span className="kbc-todos__line">:{it.line}</span>
                        <span className="kbc-todos__text">{it.text}</span>
                      </Link>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          );
        })}
      </div>
    </main>
  );
}
