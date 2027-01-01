// /memory: first the one thing that needs an answer (components/memory/MemoryCheck.tsx), then the memories agents can
// recall, by project: a few of each, and `?group=` for all of one. Everything technical is behind "...": the order of the list, and "How memory works" (`?view=how`).
// What the owner set aside has a view of its own (`?view=aside`), reached from the line that counts the memories.
//
// The filter and the lenses live in the URL, so opening a memory and coming back finds the same list at the same place.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import {
  fetchProposals,
  patchMemorySalience,
  pinMemory,
  unpinMemory,
  type MemoryScope,
  type RecallHit,
} from "../api/client";
import MemoryPromoteModal from "../components/MemoryPromoteModal";
import MemoryCheck from "../components/memory/MemoryCheck";
import { MemoryImportanceDialog, MemoryLinksDialog } from "../components/memory/MemoryDialogs";
import MemoryGroups, { MemoryChips } from "../components/memory/MemoryGroups";
import MemoryHow from "../components/memory/MemoryHow";
import MemoryList from "../components/memory/MemoryList";
import MemoryRow, { type MemoryDialog, type RowActions } from "../components/memory/MemoryRow";
import MemorySetAside from "../components/memory/MemorySetAside";
import ProvenanceThread from "../components/ProvenanceThread";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useKbs } from "../hooks/useKbs";
import { missingIn, useMemories, useMemoryGroups, useSetAsideCount } from "../hooks/useMemories";
import { useMemoryTriage } from "../hooks/useMemoryTriage";
import { kindOf } from "../lib/corpora";
import { isCapped, memoryCountText, type MemoryCount } from "../lib/memoryCount";
import { DEFAULT_SORT, MEMORY_SORTS, memorySortOf, orderLoaded, type MemorySort } from "../lib/memorySort";
import { projectName } from "../lib/memoryWords";
import { toast } from "../lib/toast";
import "../styles/memory.css";

const SCOPES: MemoryScope[] = ["all", "global", "project"];

export default function Memory() {
  const [params] = useSearchParams();
  useDocumentTitle("Memory");
  const view = params.get("view");
  if (view === "aside") return <MemorySetAside />;
  return view === "how" ? <MemoryHow /> : <MemoryPage />;
}

function MemoryPage() {
  const phone = useIsMobile();
  const [params, setParams] = useSearchParams();
  const patchParams = (edit: (next: URLSearchParams) => void) =>
    setParams(
      (prev) => {
        const next = new URLSearchParams(prev);
        edit(next);
        return next;
      },
      { replace: true },
    );
  const { pathname, search } = useLocation();
  const address = pathname + search;
  const { data: kbs } = useKbs();

  // The lenses other pages link to. `?session=` lists what one session wrote and wins over the others: its answer comes
  // from a route of its own. `?kb=` asks what a corpus of documents may see, `?scope=` where a memory is stored.
  const sessionId = params.get("session");
  const forKb = params.get("kb");
  const scope = SCOPES.find((s) => s === params.get("scope")) ?? "all";
  // A name that is no project's memory corpus counts as "every project"; before the corpora are known it cannot be
  // judged and is sent as it is.
  const asked = scope === "project" ? params.get("project") : null;
  const known = !kbs || kbs.some((k) => k.name === asked && kindOf(k) === "memory" && k.memory_scope === "project");
  const project = asked && known ? asked : null;

  const [q, setQ, urlQ] = useTypedQuery(params.get("q") ?? "", (text) =>
    patchParams((next) => {
      // A search looks through all of them.
      if (text) next.delete("group");
      if (text) next.set("q", text);
      else next.delete("q");
    }),
  );
  // On a phone the field opens from an icon. Text in it keeps it open.
  const [searchOpen, setSearchOpen] = useState(false);
  const searchShown = searchOpen || q !== "";
  const searchField = (
    <input
      className="kb-mempage__search"
      type="search"
      placeholder="Search memories…"
      aria-label="Search memories"
      value={q}
      autoFocus={phone && searchOpen}
      onChange={(e) => setQ(e.target.value)}
    />
  );
  const unlensed = !sessionId && !forKb && scope === "all";
  const plain = unlensed && !urlQ;
  const group = (plain && params.get("group")) || null;
  const grouped = plain && !group;
  const clearFilters = () => {
    setQ("");
    setSearchOpen(false);
    patchParams((next) => {
      for (const p of ["q", "scope", "project", "session", "kb", "group"]) next.delete(p);
    });
  };

  // The daemon orders the list. A search and a session come whole and in an order of their own, which they keep until
  // another one is asked for.
  const listed = !urlQ && !sessionId;
  const askedSort = params.get("sort");
  const sort = memorySortOf(askedSort);
  const setSort = (next: MemorySort) =>
    patchParams((p) => {
      if (next === DEFAULT_SORT && listed) p.delete("sort");
      else p.set("sort", next);
    });
  const memories = useMemories(scope, urlQ, sessionId, forKb, sort, project, group, !grouped);
  const { hits, refreshing, refresh, hasMore, loadingMore, moreError, loadMore } = memories;
  const byProject = useMemoryGroups(sort, plain);
  const groups = byProject.data?.groups ?? [];
  const groupHref = (name: string | null) => {
    const p = new URLSearchParams();
    if (askedSort) p.set("sort", askedSort);
    if (name) p.set("group", name);
    const query = p.toString();
    return query ? `/memory?${query}` : "/memory";
  };
  // What the page shows now: the groups, or a list.
  const view = grouped
    ? {
        loading: byProject.isPending,
        error: byProject.data || !byProject.error ? null : String(byProject.error),
        empty: groups.length === 0,
        total: byProject.data?.total ?? 0,
        missing: missingIn(byProject.data?.degraded),
      }
    : {
        // The chips stand over the list of one project: they come together.
        loading: memories.loading || (plain && byProject.isPending),
        error: memories.error,
        empty: !refreshing && hits.length === 0,
        total: memories.total,
        missing: memories.missing,
      };
  const { error, missing } = view;
  const rows = useMemo(
    () => (listed || !askedSort ? hits : orderLoaded(hits, sort)),
    [hits, listed, askedSort, sort],
  );
  const count: MemoryCount = { shown: hits.length, total: view.total, query: urlQ, fromSession: !!sessionId };
  // In the line of the count, so that it never moves the list when it arrives.
  const aside = useSetAsideCount();
  const asideDoor = aside > 0 && (
    <>
      {" \u00b7 "}
      <Link className="kb-mempage__more" to="/memory?view=aside" data-testid="memory-set-aside-door">
        Set aside: {aside}
      </Link>
    </>
  );

  // Both answers are awaited before anything is drawn, so the list never moves down under the reader's hand.
  // The field stands under the question: a search must not take the question away and move the field under the cursor.
  const check = useCheck(unlensed && !group && !(phone && urlQ));
  const ready = !view.loading && !check.wait;
  // Once the question stands there, a first search that loads must not take it away and move the field under it.
  const [begun, setBegun] = useState(false);
  useEffect(() => {
    if (ready) setBegun(true);
  }, [ready]);

  const { rowOf, dialogs } = useMemoryRows(phone, refresh);
  const paused = (kbs ?? []).filter((k) => k.paused && kindOf(k) === "memory").map((k) => k.name);

  return (
    <div className="kb-mempage" data-testid="memory-view">
      <PageHeader
        size="title"
        title="Memory"
        lede={phone ? undefined : "What Claude and omp know. They get these by themselves while they work."}
        actions={
          <>
            {phone && (
              <IconBtn
                label={searchShown ? "close search" : "search memories"}
                icon={searchShown ? <Icon.X aria-hidden="true" /> : <Icon.Search aria-hidden="true" />}
                testId="memory-search-toggle"
                className="kb-memrow__more kb-triage-ibtn"
                aria-expanded={searchShown}
                onClick={() => {
                  if (searchShown) setQ("");
                  setSearchOpen(!searchShown);
                }}
              />
            )}
            <PageMenu sort={listed || askedSort ? sort : null} onSort={setSort} />
          </>
        }
      />

      {phone && searchShown && searchField}
      {(ready || begun) && check.node}

      {sessionId ? (
        <Lens testId="memory-session-lens" words="Only memories from session" name={sessionId} onClear={clearFilters} />
      ) : forKb ? (
        <Lens testId="memory-kb-lens" words="Only memories for" name={forKb} onClear={clearFilters} />
      ) : project ? (
        <Lens
          testId="memory-scope-lens"
          words="Only memories kept for"
          name={projectName(project)}
          onClear={clearFilters}
        />
      ) : scope !== "all" ? (
        <Lens
          testId="memory-scope-lens"
          words={scope === "global" ? "Only memories from the shared corpora" : "Only memories from the projects' own corpora"}
          onClear={clearFilters}
        />
      ) : null}

      {!phone && searchField}
      {ready && plain && groups.length > 1 && (
        <MemoryChips names={groups.map((g) => g.name)} active={group} hrefOf={groupHref} phone={phone} />
      )}

      {paused.length > 0 && (
        <p className="kb-mempage__note" role="status" data-testid="memory-paused">
          {paused.join(", ")} {paused.length === 1 ? "is" : "are"} paused: new memories are not found.{" "}
          <Link to="/settings">Settings</Link>
        </p>
      )}
      {missing.length > 0 && (
        <p className="kb-mempage__note" role="status" data-testid="memory-missing">
          Some memories are missing here: {missing.join(", ")} did not answer.{" "}
          <button type="button" className="kb-mempage__more" onClick={refresh}>
            Try again
          </button>
        </p>
      )}

      {error && (
        <StateCard
          kind="degraded"
          title="The memories could not be loaded"
          reason={error}
          actions={[{ label: "Try again", onClick: refresh }]}
        />
      )}
      {!error && !ready && <LoadingRows rows={8} rowHeight="var(--memrow-h)" label="Loading memories" />}
      {!error && ready && view.empty && (
        <div data-testid="memory-empty">
          <StateCard
            kind="empty"
            icon={<Icon.Brain />}
            title={grouped ? "No memories yet" : "No memory matches"}
            reason={grouped ? "Agents write them while they work." : undefined}
            actions={grouped ? undefined : [{ label: "Show all", onClick: clearFilters }]}
          />
        </div>
      )}

      {ready && grouped && groups.length > 0 && (
        <>
          <p className="kb-mempage__count" role="status" data-testid="memory-count">
            {memoryCountText(count)}
            {asideDoor}
          </p>
          <MemoryGroups
            groups={groups}
            address={address}
            hrefOf={groupHref}
            drawRow={(h, key, name, isStop) => rowOf(h, { rowKey: key, group: name, counted: true, isStop })}
          />
        </>
      )}
      {ready && !grouped && hits.length > 0 && (
        <>
          <p className="kb-mempage__count" role="status" data-testid="memory-count">
            {refreshing ? "Searching\u2026" : memoryCountText(count)}
            {asideDoor}
          </p>
          <MemoryList
            rows={rows}
            address={address}
            phone={phone}
            refreshing={refreshing}
            hasMore={hasMore && !moreError}
            loadMore={loadMore}
            drawRow={(h, key, isStop) => rowOf(h, { rowKey: key, group, counted: !sessionId, isStop })}
          />
          {!refreshing && hasMore && (
            <p className="kb-mempage__note">
              {moreError && <span role="alert">The next memories could not be loaded: {moreError} </span>}
              <button
                type="button"
                className="kb-mempage__more"
                data-testid="memory-more-rows"
                aria-disabled={loadingMore}
                onClick={loadMore}
              >
                {loadingMore ? "Loading more memories\u2026" : moreError ? "Try again" : "Show more memories"}
              </button>
            </p>
          )}
          {!refreshing && isCapped(count) && (
            <p className="kb-mempage__note" data-testid="memory-rest">
              These are the {hits.length} best matches. One more word narrows them.
            </p>
          )}
        </>
      )}
      {dialogs}
    </div>
  );
}

/** What is typed, and what the URL (and the search) follow with 250 ms after the last key. */
function useTypedQuery(urlQ: string, write: (text: string) => void): [string, (text: string) => void, string] {
  const [q, setTyped] = useState(urlQ);
  const written = useRef(urlQ);
  const writeRef = useRef(write);
  writeRef.current = write;
  // A change that did not come from the field (Back, a link) replaces the text.
  useEffect(() => {
    if (urlQ === written.current) return;
    written.current = urlQ;
    setTyped(urlQ);
  }, [urlQ]);
  useEffect(() => {
    const text = q.trim();
    if (text === urlQ) return;
    const t = setTimeout(() => {
      written.current = text;
      writeRef.current(text);
    }, 250);
    return () => clearTimeout(t);
  }, [q, urlQ]);
  return [q, setTyped, urlQ];
}

/** How long the page waits for the questions before it goes on without them. */
const CHECK_WAIT_MS = 1500;

/**
 * The question of the page. A slow answer does not hold the list back: past CHECK_WAIT_MS one line stands in its place,
 * and says there how many wait, so nothing moves until the reader opens it.
 */
function useCheck(enabled: boolean) {
  const triage = useMemoryTriage(enabled);
  // New memories that wait for a yes are in the Inbox.
  const proposals = useQuery({ queryKey: ["proposals"], queryFn: ({ signal }) => fetchProposals({}, signal), enabled });
  const [late, setLate] = useState(false);
  const [opened, setOpened] = useState(false);
  const pending = enabled && (triage.isPending || proposals.isPending);
  useEffect(() => {
    if (!pending) return;
    const t = setTimeout(() => setLate(true), CHECK_WAIT_MS);
    return () => clearTimeout(t);
  }, [pending]);

  let node = null;
  if (!enabled) node = null;
  else if (triage.data) {
    const { items, total } = triage.data;
    node = <MemoryCheck items={items} total={total} folded={late && !opened} onUnfold={() => setOpened(true)} />;
  } else if (triage.isError) {
    node = (
      <p className="kb-mempage__note" role="status" data-testid="memory-check-error">
        The check for memories that need your answer did not work.{" "}
        <button type="button" className="kb-mempage__more" onClick={() => void triage.refetch()}>
          Try again
        </button>
      </p>
    );
  } else if (late) {
    node = (
      <p className="kb-mempage__note" role="status" data-testid="memory-check-late">
        Looking for memories that need your answer…
      </p>
    );
  }
  const wait = pending && !late;
  const count = proposals.data?.total ?? 0;
  // Whether there is a line for them is settled when the list is drawn: one that comes afterwards would push it down.
  const line = useRef<boolean | null>(null);
  if (enabled && !wait && line.current === null) line.current = count > 0 || proposals.isPending;
  let fresh = null;
  if (enabled && line.current) {
    if (count > 0) fresh = `${count === 1 ? "1 new memory waits" : `${count} new memories wait`} for your yes. `;
    else if (proposals.isPending) fresh = "Looking for new memories that wait for your yes…";
  }
  return {
    wait,
    node: (
      <>
        {node}
        {fresh && (
          <p className="kb-mempage__note" data-testid="memory-check-new">
            {fresh}
            {count > 0 && (
              <Link className="kb-mempage__more" to="/inbox">
                Show
              </Link>
            )}
          </p>
        )}
      </>
    ),
  };
}

/** The rows' own state: pins and importance shown at once while the daemon writes them, and the open window. */
function useMemoryRows(phone: boolean, refresh: () => void) {
  const [pins, setPins] = useState<Record<string, boolean>>({});
  const [weights, setWeights] = useState<Record<string, number>>({});
  const [dialog, setDialog] = useState<{ kind: MemoryDialog; hit: RecallHit } | null>(null);
  // Read through a ref: the row actions must not change with every pin.
  const now = useRef({ pins, weights });
  now.current = { pins, weights };

  const actions = useMemo<RowActions>(() => {
    const keyOf = (h: RecallHit) => `${h.kb}:${h.id}`;
    const reason = (e: unknown) => (e instanceof Error ? e.message : String(e));
    return {
      togglePin: async (h) => {
        const key = keyOf(h);
        const pinned = now.current.pins[key] ?? !!h.pinned;
        setPins((p) => ({ ...p, [key]: !pinned }));
        try {
          await (pinned ? unpinMemory(h.kb, h.id) : pinMemory(h.kb, h.id));
        } catch (e) {
          setPins((p) => ({ ...p, [key]: pinned }));
          toast.err(`Could not ${pinned ? "unpin" : "pin"} \u201c${h.title}\u201d: ${reason(e)}`);
        }
      },
      setImportance: async (h, next) => {
        const key = keyOf(h);
        const before = now.current.weights[key] ?? h.salience;
        setWeights((w) => ({ ...w, [key]: next }));
        try {
          await patchMemorySalience(h.kb, h.id, next);
        } catch (e) {
          setWeights((w) => ({ ...w, [key]: before }));
          toast.err(`The importance of \u201c${h.title}\u201d was not saved: ${reason(e)}`);
        }
      },
      open: (kind, hit) => setDialog({ kind, hit }),
      changed: refresh,
    };
  }, [refresh]);

  const rowOf = useCallback(
    (h: RecallHit, at: { rowKey: string; group: string | null; counted: boolean; isStop: boolean }) => {
      const key = `${h.kb}:${h.id}`;
      return (
        <MemoryRow
          key={at.rowKey}
          h={h}
          pinned={pins[key] ?? !!h.pinned}
          importance={weights[key] ?? h.salience}
          phone={phone}
          actions={actions}
          {...at}
        />
      );
    },
    [pins, weights, phone, actions],
  );

  let dialogs = null;
  if (dialog) {
    const { kind, hit } = dialog;
    const close = () => setDialog(null);
    if (kind === "details") {
      dialogs = (
        <ProvenanceThread
          sessionId={hit.session_id ?? null}
          memoryKb={hit.kb}
          memoryId={hit.id}
          hit={hit}
          onClose={close}
        />
      );
    } else if (kind === "links") {
      dialogs = <MemoryLinksDialog hit={hit} onChanged={refresh} onClose={close} />;
    } else if (kind === "importance") {
      dialogs = (
        <MemoryImportanceDialog
          hit={hit}
          value={weights[`${hit.kb}:${hit.id}`] ?? hit.salience}
          onSave={(next) => actions.setImportance(hit, next)}
          onClose={close}
        />
      );
    } else {
      dialogs = (
        <MemoryPromoteModal
          srcKb={hit.kb}
          artifactId={hit.id}
          title={hit.title}
          onClose={close}
          onPromoted={() => toast.ok("Copied.")}
        />
      );
    }
  }
  return { rowOf, dialogs };
}

function Lens({
  testId,
  words,
  name,
  onClear,
}: {
  testId: string;
  words: string;
  name?: string;
  onClear: () => void;
}) {
  return (
    <p className="kb-mempage__lens" data-testid={testId} role="status">
      <span>
        {words}
        {name && (
          <>
            {" "}
            <b>{name}</b>
          </>
        )}
      </span>
      <button type="button" className="kb-mempage__more" onClick={onClear}>
        Show all
      </button>
    </p>
  );
}

function PageMenu({ sort, onSort }: { sort: MemorySort | null; onSort: (next: MemorySort) => void }) {
  const navigate = useNavigate();
  const items: MenuItem[] = [
    { heading: "Order" },
    ...MEMORY_SORTS.map((s) => ({
      id: s.id,
      label: s.label,
      icon: <span className="kb-mempage__tick">{s.id === sort && <Icon.Check aria-hidden="true" />}</span>,
      attrs: {
        role: "menuitemradio",
        "aria-checked": String(s.id === sort),
        "data-testid": `memory-sort-${s.id}`,
      },
      onSelect: () => onSort(s.id),
    })),
    { rule: true },
    {
      id: "how",
      label: "How memory works",
      icon: <Icon.Info aria-hidden="true" />,
      attrs: { "data-testid": "memory-how-door" },
      onSelect: () => navigate("/memory?view=how"),
    },
  ];
  return (
    <Menu
      fixed
      align="end"
      surfaceLabel="order of the memories, and how memory works"
      items={items}
      trigger={{
        label: "more about this page",
        icon: <Icon.More aria-hidden="true" />,
        testId: "memory-menu",
        className: "kb-memrow__more kb-triage-ibtn",
      }}
    />
  );
}
