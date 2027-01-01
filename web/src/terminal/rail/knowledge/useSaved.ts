// KNOW2 - the list "Saved" of the Knowledge tab, and the mark on the tab.

import { useMemo } from "react";
import type { PanelMark } from "@kb/ui/SidePanel";
import type { SessionMemoryHit } from "../../../api/generated/SessionMemoryHit";
import { useKbs } from "../../../hooks/useKbs";
import { isDraft } from "../../files/useForYou";
import { isDocument } from "../../review/seeApi";
import { useTermRail } from "../context";
import { useSeenAt } from "../shared/seenRows";
import { memKey } from "./knowledgeRows";
import { useKnowledgeMemories } from "./useKnowledge";

/** What he has seen of the list is kept under this name (`seenRows.ts`). */
export const SAVED = "knowledge-saved";
/** What he saved himself in this tab: it is in the list and is no news. For this page load. */
const own = new Set<string>();
export const rememberOwn = (key: string): void => {
  own.add(key);
};
export const isOwn = (key: string): boolean => own.has(key);
const savedAt = (h: SessionMemoryHit): number => h.about?.created_unix ?? h.mtime_unix ?? 0;
export const savedTime = (h: SessionMemoryHit): number => (own.has(memKey(h)) ? 0 : savedAt(h) * 1000);

const NONE: readonly SessionMemoryHit[] = [];

/** The memories this session wrote, the newest first. Its documents are in Files, under "For you". Undefined while they are read. */
export function useSaved(sid: string | undefined) {
  const q = useKnowledgeMemories(sid);
  const found = q.data?.kind === "ok" && Array.isArray(q.data.data.memories) ? q.data.data.memories : NONE;
  const kbs = useKbs({ enabled: found.length > 0 });
  const known = kbs.data;
  const rows = useMemo(() => {
    const lanes = new Set((Array.isArray(known) ? known : []).filter((k) => k.memory_scope != null).map((k) => k.name));
    return found.filter((m) => !isDocument(m) || (lanes.has(m.kb) && !isDraft(m))).sort((a, b) => savedAt(b) - savedAt(a));
  }, [found, known]);
  const waits = (sid !== undefined && q.isPending) || (found.length > 0 && kbs.isPending);
  return { rows: waits ? undefined : rows, failed: q.isError && q.data === undefined, asOf: q.dataUpdatedAt, retry: () => void q.refetch() };
}

/** The quiet dot on the Knowledge tab: the agent saved something that was not seen yet. What kb gave it never marks the tab. */
export function useKnowledgeMark(): PanelMark | undefined {
  const { termId, sid } = useTermRail();
  const seen = useSeenAt(SAVED, termId);
  const { rows } = useSaved(sid);
  const fresh = (rows ?? []).filter((r) => savedTime(r) > seen).length;
  return fresh === 0 ? undefined : { tone: "new", text: `${fresh} new saved`, attrs: { "data-testid": "knowledge-mark" } };
}
