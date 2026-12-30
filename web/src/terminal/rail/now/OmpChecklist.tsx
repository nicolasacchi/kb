// ASKTODO - the Now tab's checklist line for an omp session. It reads what the Conversation view
// reads: the newest capture's turns (the same cache), plus the terminal's live tail while the agent
// works (one read otherwise). When the loaded turns hold no todo call it looks a bounded way back.
// Mounted for omp only, so another harness makes no read for it.

import { useMemo, type ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchSessionTurns } from "../../../api/sessions";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import { useConvTail } from "../../../hooks/useConvTail";
import { useConvTurns } from "../../../hooks/useConvTurns";
import { isWorkingRow } from "../../convview/convState";
import { mergeTail, newestHeldId } from "../../convview/mergeTail";
import { checklistLine, latestChecklist, olderChecklist } from "./checklist";

/** This line's own, slower poll of the tail: one line needs no 3 s. */
const CHECKLIST_POLL_MS = 15_000;

export function OmpChecklist({ termId, sid, row }: { termId: string; sid: string; row: LiveStatusRow | null }): ReactElement | null {
  const { value, loadedFrom } = useConvTurns(sid, { enabled: true });
  const held = useMemo(() => (value?.windows ?? []).flatMap((w) => w.turns), [value]);
  const after = useMemo(() => newestHeldId(held), [held]);
  const working = isWorkingRow(row ?? undefined) && row?.blocked !== true;
  // Its own key: on the view's key two timers would ask twice as often, and one hook's answer
  // would drop the words the other holds.
  const { result } = useConvTail(termId, sid, {
    scope: "checklist",
    pollMs: CHECKLIST_POLL_MS,
    open: true,
    working,
    catchUp: !working,
    ready: value !== undefined,
    after,
  });
  const { found, gap } = useMemo(() => {
    const merged = mergeTail(held, result, { sid });
    // With a gap the captured list may be an old one; only the tail's own turns are newer.
    const turns = merged.gap ? (result?.turns ?? []) : [...held.map((t) => merged.replacements.get(t.id) ?? t), ...merged.turns];
    return { found: latestChecklist(turns), gap: merged.gap };
  }, [held, result, sid]);
  // Turns before the loaded ones do not change, so one look per start is enough (no capture refetch).
  const before = found === undefined && !gap ? (loadedFrom ?? 0) : 0;
  const older = useQuery({
    queryKey: ["sessions", "checklist-before", sid, before],
    enabled: before > 0,
    staleTime: Infinity,
    retry: false,
    queryFn: ({ signal }) => olderChecklist(before, async (range) => (await fetchSessionTurns(sid, range, signal)).turns),
  });
  const list = found === undefined ? (before > 0 ? older.data : null) : found;
  if (!list) return null;
  return (
    <section className="kb-nowrail__section" data-testid="now-sec-checklist" aria-label="Checklist">
      <header className="kb-nowrail__sechead">
        <h3 className="kb-panel__title">Checklist</h3>
      </header>
      <p className="kb-nowrail__lead" data-testid="now-checklist" dir="auto">
        {checklistLine(list)}
      </p>
    </section>
  );
}
