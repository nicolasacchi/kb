import { useQuery } from "@tanstack/react-query";
import { search } from "../api/client";
import type { Hit } from "../api/generated/Hit";
import { isDocumentKb, type CorpusRow } from "../lib/corpora";

/** How many begun documents the Library shows. */
export const CONTINUE_MAX = 3;
// Asked for with some to spare: the answer covers every corpus, and memories and sessions are left out here.
const ASKED = 12;

/** A begun document and the corpus it is in. */
export type BegunDoc = Hit & { kb: string };

// The first key part after "search" is what the event bridge reads to know whom a change can reach.
const KEY = ["search", JSON.stringify({ scope: "all" }), "continue-reading"] as const;

/**
 * What was begun and not finished, the last opened first, over every corpus of documents. One request, and only where
 * it is shown (`enabled`). Reading has no event of its own, so the answer goes stale by itself.
 */
export function useContinueReading(
  kbs: readonly CorpusRow[],
  enabled: boolean,
): { rows: BegunDoc[]; pending: boolean } {
  const q = useQuery({
    queryKey: KEY,
    enabled,
    queryFn: ({ signal }) =>
      search("", { scope: "all", read: ["in_progress"], sort: "opened", limit: ASKED, rich: true, signal }),
    staleTime: 15_000,
  });
  const rows = (q.data?.hits ?? [])
    .filter((h): h is BegunDoc => !!h.kb && isDocumentKb(h.kb, kbs))
    .slice(0, CONTINUE_MAX);
  return { rows, pending: enabled && q.isPending };
}
