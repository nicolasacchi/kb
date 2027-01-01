import { useEffect, useState } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import { search, type SearchHit, type SearchOptions, type SearchResponse } from "../api/client";
import { findConversations, findPosts, lookUp } from "../api/found";
import type { DegradedLane } from "../api/generated/DegradedLane";
import type { FoundAbout } from "../api/generated/FoundAbout";
import type { FoundConversation } from "../api/generated/FoundConversation";
import type { FoundPost } from "../api/generated/FoundPost";
import type { FoundThing } from "../api/generated/FoundThing";
import type { SessionsFindReply } from "../api/generated/SessionsFindReply";
import type { SessionsFindRequest } from "../api/generated/SessionsFindRequest";
import type { SlatesSearchRequest } from "../api/generated/SlatesSearchRequest";
import type { SlatesSearchResponse } from "../api/generated/SlatesSearchResponse";

// The wide half of the page Search: what the other corpora, the conversations, the memories and the boards hold, and
// what a pasted text is. What it asks is pinned with the command `kb search` (`tests/fixtures/search-asks.json`). It
// makes the daemon read every corpus and takes a second or more, so it is asked when the person has stopped typing or
// presses Enter, never at every letter.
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

export type Part<T, N = never> = {
  /** `off`: not asked. `waiting`: no answer to these words yet. */
  state: "off" | "waiting" | "failed" | "done";
  /** They hold the words. */
  rows: readonly T[];
  /** They do not, or not all of them, and are near. */
  near: readonly N[];
  /** They hold the words, and are runs that worked by themselves: said in one line, and shown when they are asked for. */
  runs?: readonly T[];
  /** There are more than these, and a longer question would find them. */
  more: boolean;
  /** What gave no answer, or not in time, by its name. */
  missing: readonly string[];
  /** How many projects have the name that was chosen. All of them are in the rows. */
  called?: number;
  /** The search for what is near gave no answer. The rows are all there. */
  nearLate?: boolean;
  /** It is being asked again. The state and the rows stay until the answer. */
  busy?: boolean;
  retry: () => void;
};

/** What a pasted text is, with the page address each thing has. */
export type Thing = { thing: FoundThing; path?: string };

export type WideArgs = {
  q: string;
  /** What was in the field when Enter was pressed last. */
  entered: string | null;
  /** The words are a link, an id, a file name or the number of a post. */
  reference: boolean;
  documents: boolean;
  conversations: boolean;
  memories: boolean;
  boards: boolean;
  /** The caller may use terminals. */
  terminals: boolean;
  /** The corpus that is asked by itself, and not again here. */
  except?: string;
  /** The way of searching, the order and the filters. The filters are for documents. */
  mode: SearchOptions["mode"];
  filters: SearchOptions;
  /** The choices under Conversations, under Memories (the day a memory was kept) and under Boards. */
  talks?: Pick<SessionsFindRequest, "project" | "since_unix" | "until_unix">;
  kept?: Pick<SessionsFindRequest, "project" | "since_unix" | "until_unix">;
  posts?: Pick<SlatesSearchRequest, "board" | "since_unix" | "until_unix">;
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

type Answer<T, N> = Pick<Part<T, N>, "rows" | "missing" | "runs" | "nearLate" | "called"> & { near?: readonly N[]; more?: boolean };

function partOf<A, T, N = never>(on: boolean, rested: boolean, r: UseQueryResult<A>, read: (a: A) => Answer<T, N>): Part<T, N> {
  const none = { rows: NONE, near: NONE, more: false, missing: NONE, retry: () => void r.refetch() };
  if (!on) return { ...none, state: "off" };
  if (!rested) return { ...none, state: "waiting" };
  if (r.data !== undefined) return { ...none, ...read(r.data), state: "done", busy: r.isFetching };
  // A second try after a failure stays "failed" while it runs: "waiting" would take away the groups under it.
  if (r.errorUpdateCount > 0) return { ...none, state: "failed", busy: r.isFetching };
  return { ...none, state: "waiting" };
}

const hitsOf = (d: SearchResponse): Answer<SearchHit, never> => ({
  rows: d.hits,
  missing: missingOf(d.degraded, "search"),
  called: d.narrowed?.projects?.length,
});

/** The conversations that may hold the words and were not read in time are rows too: they say so themselves. */
const talksOf = (d: SessionsFindReply): Answer<FoundConversation, FoundAbout> => ({
  rows: [...d.sessions, ...d.unread],
  near: d.about,
  runs: d.runs,
  more: d.more,
  // "said" is the index of all that was said: where it does not have every conversation yet, the short ones and the ends of the long ones were searched.
  missing: [...missingOf(d.degraded, "words"), ...(missingOf(d.degraded, "said").length > 0 ? ["the middle of long conversations"] : [])],
  nearLate: missingOf(d.degraded, "recollect").length > 0,
  called: d.projects?.length,
});

function postsOf(d: SlatesSearchResponse): Answer<FoundPost, FoundPost> {
  const unread = d.unreadable.map((u) => (u.archive === undefined ? u.board : `an old part of ${u.board}`));
  return { rows: d.posts, near: d.some, more: d.more, missing: [...new Set([...unread, ...d.late])] };
}

function thingsOf({ answer, paths }: Awaited<ReturnType<typeof lookUp>>): Answer<Thing, never> {
  const rows: Thing[] = [];
  const missing = answer.degraded.map((d) => d.kb);
  for (const thing of answer.hits) {
    const path = paths[`${thing.kb}/${thing.id}`];
    // Without its path a document has no page address, so it cannot be a row.
    if ((thing.kind === "document" || thing.kind === "memory") && path === undefined) missing.push(thing.kb ?? "a corpus");
    else rows.push({ thing, path });
  }
  // The caller cannot be told whether a terminal is open. It matters only when nothing else was found.
  if (rows.length === 0 && answer.not_asked.length > 0) missing.push("open terminals");
  return { rows, more: answer.more, missing: [...new Set(missing)] };
}

export function useWideSearch(a: WideArgs): {
  reference: Part<Thing>;
  documents: Part<SearchHit>;
  conversations: Part<FoundConversation, FoundAbout>;
  memories: Part<SearchHit>;
  boards: Part<FoundPost, FoundPost>;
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
    project: a.kept?.project,
    sinceUnix: a.kept?.since_unix,
    untilUnix: a.kept?.until_unix,
    sinceField: a.kept?.since_unix !== undefined || a.kept?.until_unix !== undefined ? "created" : undefined,
    limit: FEW_LIMIT,
    deadlineMs: WIDE_DEADLINE_MS,
    rich: true,
  };
  const talk: SessionsFindRequest = { text: words, ...a.talks, limit: FEW_LIMIT };
  const post: SlatesSearchRequest = { text: words, ...a.posts, limit: FEW_LIMIT };
  const reference = useQuery({
    queryKey: ["search-wide", "reference", words, a.terminals] as const,
    enabled: a.reference && rested,
    // A terminal that was open a moment ago can be closed now.
    staleTime: 0,
    queryFn: ({ signal }) => lookUp(words, a.terminals, signal),
  });
  const documents = useQuery({
    queryKey: ["search-wide", "documents", words, docs] as const,
    enabled: a.documents && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => search(words, { ...docs, signal }),
    // "Show more" is the same question with a longer answer: what is there stays until it comes.
    placeholderData: (before: SearchResponse | undefined, asked) => (sameButLonger(asked?.queryKey, words, docs) ? before : undefined),
  });
  const conversations = useQuery({
    queryKey: ["search-wide", "conversations", words, talk] as const,
    enabled: a.conversations && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => findConversations(talk, signal),
  });
  const memories = useQuery({
    queryKey: ["search-wide", "memories", words, memo] as const,
    enabled: a.memories && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => search(words, { ...memo, signal }),
  });
  const boards = useQuery({
    queryKey: ["search-wide", "boards", words, post] as const,
    enabled: a.boards && rested,
    staleTime: FRESH_MS,
    queryFn: ({ signal }) => findPosts(post, signal),
  });
  return {
    reference: partOf(a.reference, rested, reference, thingsOf),
    documents: partOf(a.documents, rested, documents, hitsOf),
    conversations: partOf(a.conversations, rested, conversations, talksOf),
    memories: partOf(a.memories, rested, memories, hitsOf),
    boards: partOf(a.boards, rested, boards, postsOf),
  };
}
