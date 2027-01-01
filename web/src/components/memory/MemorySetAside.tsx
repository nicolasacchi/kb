// /memory?view=aside: what the owner set aside, in every project, with an Undo on each line. Nothing is deleted here,
// and a line he pressed stays where it is, so a second press of the same button takes it back.

import { useMemo, useRef, useState, type MouseEvent } from "react";
import { useInfiniteQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import { fetchSetAsideMemories, removeMemoryVerdict, setMemoryVerdict } from "../../api/client";
import type { SetAsideMemory } from "../../api/generated/SetAsideMemory";
import { useDocumentTitle } from "../../hooks/useDocumentTitle";
import { artifactHref } from "../../lib/artifactHref";
import { groupedNumber } from "../../lib/numberText";
import { compactDate } from "../../lib/time";
import { toast } from "../../lib/toast";
import "../../styles/memory.css";

const PAGE = 50;

/** One line: a memory can have one for "wrong" and one for each project it is not needed in. */
const lineKey = (m: SetAsideMemory) => `${m.kb}:${m.id}:${m.verdict.verdict}:${m.verdict.project ?? ""}`;

/** The order of the daemon: the newest press first. */
const newestFirst = (a: SetAsideMemory, b: SetAsideMemory) =>
  b.verdict.at - a.verdict.at || lineKey(a).localeCompare(lineKey(b));

type Pressed = { row: SetAsideMemory; undone: boolean };

export default function MemorySetAside() {
  useDocumentTitle("Set aside");
  const query = useInfiniteQuery({
    // Under ["memories"]: a verdict made elsewhere reads it again.
    queryKey: ["memories", "set-aside", "list"] as const,
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) => fetchSetAsideMemories({ limit: PAGE, cursor: pageParam }, signal),
    getNextPageParam: (last) => last.next_cursor ?? null,
  });
  // The lines pressed here, as they were then: the daemon drops one that was taken back, the page keeps it.
  const [pressed, setPressed] = useState<ReadonlyMap<string, Pressed>>(new Map());
  const busy = useRef(new Set<string>());

  const rows = useMemo(() => {
    const byKey = new Map<string, SetAsideMemory>();
    for (const m of query.data?.pages.flatMap((p) => p.memories) ?? []) byKey.set(lineKey(m), m);
    // A line set aside again has a new time. It keeps its old place.
    for (const [key, { row }] of pressed) byKey.set(key, row);
    return [...byKey.values()].sort(newestFirst);
  }, [query.data, pressed]);
  const missing = [...new Set((query.data?.pages ?? []).flatMap((p) => (p.degraded ?? []).map((d) => d.kb)))];
  const total = query.data?.pages.at(-1)?.total ?? 0;

  const press = async (row: SetAsideMemory, e: MouseEvent) => {
    // The second click of a double click lands on the button that took the place of the first.
    if (e.detail > 1) return;
    const key = lineKey(row);
    if (busy.current.has(key)) return;
    busy.current.add(key);
    const undone = pressed.get(key)?.undone ?? false;
    const { verdict, project, note } = row.verdict;
    try {
      if (undone) await setMemoryVerdict(row.kb, row.id, { verdict, project, note });
      else await removeMemoryVerdict(row.kb, row.id, verdict, project);
      setPressed((prev) => new Map(prev).set(key, { row, undone: !undone }));
    } catch (err) {
      const what = undone ? "set aside again" : "taken back";
      toast.err(`\u201c${row.title}\u201d was not ${what}: ${err instanceof Error ? err.message : String(err)}`);
    } finally {
      busy.current.delete(key);
    }
  };

  /** What an Undo did. It says so when agents still do not get the memory. */
  const takenBack = ({ kb, id, verdict, about }: SetAsideMemory): string => {
    const another = (about.verdicts ?? []).some((v) => {
      const other = `${kb}:${id}:${v.verdict}:${v.project ?? ""}`;
      return (
        v.verdict !== "useful" &&
        !(v.verdict === verdict.verdict && v.project === verdict.project) &&
        !pressed.get(other)?.undone
      );
    });
    if (another) return "Taken back. It is still set aside by another line.";
    if (about.replaced_by) return "Taken back. A newer memory still replaces it.";
    if (about.below_floor) return "Taken back. Its importance is too low for agents to get it.";
    const who = verdict.project ? `agents in ${verdict.project}` : "agents";
    return `Taken back. kb gives it to ${who} again.`;
  };

  return (
    <div className="kb-mempage" data-testid="memory-set-aside">
      <PageHeader
        size="title"
        title="Set aside"
        lede="Memories you took from the agents. Undo gives one back."
        actions={
          <Link className="kb-mempage__more" to="/memory">
            Back to Memory
          </Link>
        }
      />
      {missing.length > 0 && (
        <p className="kb-mempage__note" role="status" data-testid="memory-missing">
          Some memories are missing here: {missing.join(", ")} did not answer.{" "}
          <button type="button" className="kb-mempage__more" onClick={() => void query.refetch()}>
            Try again
          </button>
        </p>
      )}
      {query.isError && !query.data && (
        <StateCard
          kind="degraded"
          title="The list could not be loaded"
          reason={String(query.error)}
          actions={[{ label: "Try again", onClick: () => void query.refetch() }]}
        />
      )}
      {query.isPending && <LoadingRows rows={4} rowHeight="var(--memrow-h)" label="Loading set-aside memories" />}
      {query.data && rows.length === 0 && missing.length === 0 && (
        <StateCard kind="empty" icon={<Icon.Brain />} title="Nothing is set aside" />
      )}
      {query.data && rows.length > 0 && (
        <>
          <p className="kb-mempage__count" role="status" data-testid="memory-aside-count">
            {groupedNumber(total)} set aside
          </p>
          <ul className="kb-memaside">
            {rows.map((row) => {
              const key = lineKey(row);
              const undone = pressed.get(key)?.undone ?? false;
              const why = row.verdict.project ? `not needed in ${row.verdict.project}` : "wrong or old";
              return (
                <li className="kb-memaside__row" key={key} data-testid="memory-aside-row" data-id={row.id}>
                  <span className="kb-memaside__text">
                    <Link className="kb-memaside__title" to={artifactHref(row.kb, row.source_relative)}>
                      {row.title}
                    </Link>
                    <span className="kb-memaside__facts" data-testid="memory-aside-facts" aria-live="polite">
                      {undone ? takenBack(row) : `${why} \u00b7 ${compactDate(row.verdict.at)}`}
                    </span>
                    {row.verdict.note && <span className="kb-memaside__note">{row.verdict.note}</span>}
                  </span>
                  <button
                    type="button"
                    className="kb-mempage__more kb-memaside__act"
                    data-testid="memory-aside-act"
                    onClick={(e) => void press(row, e)}
                  >
                    {undone ? "Set aside again" : "Undo"}
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {query.hasNextPage && (
        <p className="kb-mempage__note">
          {query.isFetchNextPageError && <span role="alert">The next ones could not be loaded. </span>}
          <button
            type="button"
            className="kb-mempage__more"
            data-testid="memory-aside-rest"
            aria-disabled={query.isFetchingNextPage}
            onClick={() => {
              if (!query.isFetchingNextPage) void query.fetchNextPage();
            }}
          >
            Show more
          </button>
        </p>
      )}
    </div>
  );
}
