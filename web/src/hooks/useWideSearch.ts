import { useEffect, useState } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { search, type SearchHit, type SearchOptions, type SearchResponse } from "../api/client";
import { fetchConversations } from "../api/sessions";
import type { DegradedLane } from "../api/generated/DegradedLane";
import type { RecollectSessionOut } from "../api/generated/RecollectSessionOut";

// The wide half of the page Search: what the other corpora, the conversations and the memories hold. It makes the
// daemon read every corpus and takes a second or more, so it is asked when the person has stopped typing or presses
// Enter, never at every letter.
//
// A document that is written somewhere else does not ask it again: an answer that moves while it is read is worse than
// one that is a few minutes old. Its keys are outside the ["search"] prefix for that reason (api/queryClient.ts), it
// grows old by itself, and "Try again" asks at once.

export const WIDE_PAUSE_MS = 600;
export const WIDE_LIMIT = 50;
export const FEW_LIMIT = 20;
/** A corpus that has not answered by then is named on the page instead of being waited for. */
export const WIDE_DEADLINE_MS = 8_000;
const FRESH_MS = 5 * 60_000;

/** The words to ask about: `q` once it rested, at once when it is what was `entered`. */
export function useRestedWords(q: string, entered: string | null): string {
  const [words, setWords] = useState(q);
  useEffect(() => {
    if (q === words) return;
    if (q === entered) {
      setWords(q);
      return;
    }
    const t = setTimeout(() => setWords(q), WIDE_PAUSE_MS);
    return () => clearTimeout(t);
  }, [q, entered, words]);
  return q === entered ? q : words;
}

export type Part<T> = {
  /** `off`: not asked. `waiting`: no answer to these words yet. */
  state: "off" | "waiting" | "failed" | "done";
  rows: readonly T[];
  /** The corpora that gave no answer, or not in time. */
  missing: readonly string[];
  /** It is being asked again. The state and the rows stay until the answer. */
  busy?: boolean;
  retry: () => void;
};

export type WideArgs = {
  q: string;
  /** What was in the field when Enter was pressed last. */
  entered: string | null;
  documents: boolean;
  conversations: boolean;
  memories: boolean;
  /** The corpus that is asked by itself, and not again here. */
  except?: string;
  /** The way of searching, the order and the filters. The filters are for documents. */
  mode: SearchOptions["mode"];
  filters: SearchOptions;
};

/** A lane like "search.vector" is a corpus that did answer, from its words alone. */
const missingOf = (degraded: readonly DegradedLane[] | undefined, lane: string): string[] =>
  (degraded ?? []).filter((d) => d.lane === lane).map((d) => d.kb);

function sameButLonger(asked: readonly unknown[] | undefined, words: string, docs: SearchOptions): boolean {
  const before = asked?.[3] as SearchOptions | undefined;
  const plain = (o: SearchOptions) => JSON.stringify({ ...o, limit: undefined });
  return before !== undefined && asked?.[2] === words && plain(before) === plain(docs);
}

const NONE: readonly never[] = [];

function partOf<A, T>(
  on: boolean,
  rested: boolean,
  r: UseQueryResult<A>,
  rows: (a: A) => readonly T[],
  missing: (a: A) => readonly string[],
): Part<T> {
  const retry = () => void r.refetch();
  if (!on) return { state: "off", rows: NONE, missing: NONE, retry };
  if (!rested) return { state: "waiting", rows: NONE, missing: NONE, retry };
  if (r.data !== undefined) return { state: "done", rows: rows(r.data), missing: missing(r.data), busy: r.isFetching, retry };
  // A second try after a failure stays "failed" while it runs: "waiting" would take away the groups under it.
  if (r.errorUpdateCount > 0) return { state: "failed", rows: NONE, missing: NONE, busy: r.isFetching, retry };
  return { state: "waiting", rows: NONE, missing: NONE, retry };
}

export function useWideSearch(a: WideArgs): {
  documents: Part<SearchHit>;
  conversations: Part<RecollectSessionOut>;
  memories: Part<SearchHit>;
} {
  const words = useRestedWords(a.q, a.entered);
  const rested = words === a.q;
  const docs: SearchOptions = {
    ...a.filters,
    mode: a.mode,
    scope: "all",
    holds: "documents,files",
    except: a.except,
    limit: a.filters.limit ?? WIDE_LIMIT,
    deadlineMs: WIDE_DEADLINE_MS,
    rich: true,
  };
  const memo: SearchOptions = {
    mode: a.mode,
    scope: "all",
    holds: "memory",
    limit: FEW_LIMIT,
    deadlineMs: WIDE_DEADLINE_MS,
    rich: true,
  };
  const documents = useQuery({
    queryKey: ["search-wide", "documents", words, docs] as const,
    enabled: a.documents && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => search(words, { ...docs, signal }),
    // "Show more" is the same question with a longer answer: what is there stays until it comes.
    placeholderData: (before: SearchResponse | undefined, asked) => (sameButLonger(asked?.queryKey, words, docs) ? before : undefined),
  });
  const conversations = useQuery({
    queryKey: ["sessions", "recollect", "", words, FEW_LIMIT] as const,
    enabled: a.conversations && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => fetchConversations(words, FEW_LIMIT, WIDE_DEADLINE_MS, signal),
  });
  const memories = useQuery({
    queryKey: ["search-wide", "memories", words, memo] as const,
    enabled: a.memories && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => search(words, { ...memo, signal }),
  });
  return {
    documents: partOf(a.documents, rested, documents, (d) => d.hits, (d) => missingOf(d.degraded, "search")),
    conversations: partOf(a.conversations, rested, conversations, (d) => d.sessions, (d) => missingOf(d.degraded, "recollect")),
    memories: partOf(a.memories, rested, memories, (d) => d.hits, (d) => missingOf(d.degraded, "search")),
  };
}
