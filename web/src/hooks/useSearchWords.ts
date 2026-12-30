import { useQuery } from "@tanstack/react-query";
import { askAboutWords } from "../api/found";
import type { SearchedKind } from "../api/generated/SearchedKind";
import type { SearchWordsReply } from "../api/generated/SearchWordsReply";
import type { SearchWordsRequest } from "../api/generated/SearchWordsRequest";
import { useRestedWords } from "./useWideSearch";

// Which word of a search is nowhere, and what could be meant. Asked only when the page found nothing or almost nothing.
// Without an answer the page simply says less, so a failure is not shown and not asked again.

/** The daemon says what it knows after 2.5 s. */
export const WORDS_LATE_MS = 4_000;
const FRESH_MS = 5 * 60_000;
const ALL_KINDS = 4;

export function useSearchWords(a: {
  q: string;
  entered: string | null;
  on: boolean;
  kinds: readonly SearchedKind[];
  /** The one corpus that was searched, instead of the kinds. */
  kb?: string;
}): { waiting: boolean; answer?: SearchWordsReply } {
  const words = useRestedWords(a.q, a.entered);
  const rested = words === a.q;
  const body: SearchWordsRequest = a.kb
    ? { text: words, kb: a.kb }
    : a.kinds.length === ALL_KINDS
      ? { text: words }
      : { text: words, kinds: [...a.kinds] };
  const r = useQuery({
    queryKey: ["search-wide", "words", body] as const,
    enabled: a.on && rested,
    staleTime: FRESH_MS,
    retry: false,
    queryFn: ({ signal }) =>
      Promise.race([
        askAboutWords(body, signal),
        new Promise<never>((_, late) => {
          setTimeout(() => late(new Error("words of a search: late")), WORDS_LATE_MS);
        }),
      ]),
  });
  if (!a.on) return { waiting: false };
  if (!rested) return { waiting: true };
  return { waiting: r.isPending, answer: r.data };
}
