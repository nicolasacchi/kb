// The rows of "For you" (`forYou.ts`) of the shown terminal, and the mark on the Files tab.
//
// Reads: the documents of the session in kb (the query of the Knowledge tab) and the end of the conversation, both
// refreshed by a capture. With the tab on the page also the whole conversation, once. The folder is asked only when a
// turn names something. A closed tab reads no more than the end, so its mark speaks of that and of the documents, and
// it reads that only when kb saved the session after the list he last looked at: opening a terminal reads no
// conversation. The time of the save is kept for that (`FOR_YOU_READ`), not the time of the newest row: a session goes
// on long after its last picture.
// A session known from its live state alone was not saved: there is no conversation to ask for.

import { useMemo } from "react";
import type { PanelMark } from "@kb/ui/SidePanel";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { useKbs } from "../../hooks/useKbs";
import { hasNoConversation, keepsPictures } from "../harnessCaps";
import { useTermRail } from "../rail/context";
import { useKnowledgeMemories } from "../rail/knowledge/useKnowledge";
import { useSeenAt } from "../rail/shared/seenRows";
import { isDocument } from "../review/seeApi";
import { useSessionEnd, useSessionReading } from "../sessionImages";
import { useTermProject } from "../useTermProject";
import { asksFolder, forYou, joinTurns, type ForYouRow, type TurnFiles } from "./forYou";
import { useAgentRecent } from "./useAgentRecent";
import { useRunning } from "./useRunning";

/** What he has seen of the list is kept under this name (`seenRows.ts`). */
export const FOR_YOU = "files-foryou";
/** The save of the session he has seen the list of. */
export const FOR_YOU_READ = "files-foryou-read";
export const rowKey = (r: ForYouRow): string => r.key;
export const rowTime = (r: ForYouRow): number => r.at * 1000;

/** Where `kb desk` puts a draft, in whatever corpus. */
export const isDraft = (d: SessionMemoryHit): boolean => d.source_relative.startsWith("handoff/");

const NO_DOCS: readonly SessionMemoryHit[] = [];
const NO_TURNS: readonly TurnFiles[] = [];
const waits = (q: { isPending: boolean; fetchStatus: string }): boolean => q.isPending && q.fetchStatus !== "idle";

export interface ForYouList {
  /** Undefined until every read has answered or failed. */
  rows: ForYouRow[] | undefined;
  failed: boolean;
  retry: () => void;
  /** Unix seconds of the last turn that was read. */
  captured: number | null;
  /** When the session was saved that these rows are of, in ms; 0 while a read is out or failed, or when not known. */
  savedAt: number;
}

/** `none`: the documents, and of the conversation what was read before. */
export type Reads = "whole" | "end" | "none";

export function useForYou(reads: Reads): ForYouList {
  const { termId, sid = "", harness, cwd } = useTermRail();
  const { running } = useRunning(termId);
  const memories = useKnowledgeMemories(sid === "" ? undefined : sid);
  const lane = memories.data;
  const found = lane?.kind === "ok" && Array.isArray(lane.data.memories) ? lane.data.memories : NO_DOCS;
  const documents = useMemo(() => found.filter(isDocument), [found]);
  // Which corpora hold memories: a document is not shown before that is known.
  const kbs = useKbs({ enabled: documents.length > 0 });
  const { state, failed: noCard, detail } = useTermProject();
  // Only a card that says so holds the reads back: when it cannot be read they are tried.
  const asking = sid !== "" && state === "unknown" && !noCard;
  const saved = !asking && state !== "pending";
  const all = useSessionReading(sid, saved && reads === "whole");
  const end = useSessionEnd(sid, saved && reads !== "none");
  const turns = useMemo(() => joinTurns(all.data?.turns ?? NO_TURNS, end.data?.turns ?? NO_TURNS), [all.data, end.data]);
  const folder = useAgentRecent(termId, running && cwd !== undefined && asksFolder(turns));

  const known = kbs.data;
  const docs = useMemo(() => {
    const lanes = new Set((known ?? []).filter((k) => k.memory_scope != null).map((k) => k.name));
    // The pages about kept files have a list of their own.
    const files = knownIdentity()?.terminal?.files?.kb;
    return known === undefined ? NO_DOCS : documents.filter((d) => d.kb !== files && (isDraft(d) || !lanes.has(d.kb)));
  }, [documents, known]);
  const recent = running ? (folder.data ?? null) : null;
  const rows = useMemo(() => forYou({ cwd, turns, stored: keepsPictures(harness), recent, docs }), [cwd, turns, harness, recent, docs]);

  // A read that fails leaves what the others gave.
  const failed = (memories.isError && lane === undefined) || (documents.length > 0 && kbs.isError && known === undefined) || (all.isError && all.data === undefined) || (end.isError && end.data === undefined);
  const ready = !asking && !waits(memories) && !(documents.length > 0 && waits(kbs)) && !waits(all) && !waits(end) && !waits(folder);
  const settled = ready && !failed && ![memories, all, end, folder].some((q) => q.isFetching);
  return {
    rows: ready ? rows : undefined,
    failed,
    retry: () => {
      for (const q of [memories, all, end]) if (q.isError) void q.refetch();
      if (kbs.isError) void kbs.refetch();
    },
    captured: turns.reduce<number | null>((at, t) => (t.ended !== null && t.ended > (at ?? 0) ? t.ended : at), null),
    savedAt: settled && detail !== null ? detail.ended_at * 1000 : 0,
  };
}

/** The quiet dot on the Files tab: something in "For you" was not seen yet. */
export function useFilesMark(): PanelMark | undefined {
  const { termId, harness, sid } = useTermRail();
  const seen = useSeenAt(FOR_YOU, termId);
  const read = useSeenAt(FOR_YOU_READ, termId);
  const { detail } = useTermProject();
  const { rows } = useForYou(detail !== null && detail.ended_at * 1000 > read ? "end" : "none");
  if (sid === undefined && hasNoConversation(harness)) return undefined;
  const fresh = (rows ?? []).filter((r) => rowTime(r) > seen).length;
  return fresh === 0 ? undefined : { tone: "new", text: `${fresh} new for you`, attrs: { "data-testid": "files-mark" } };
}
