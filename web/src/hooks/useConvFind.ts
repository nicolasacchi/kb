// CONV3 — whole-session find for the Conversation rail: `fields=conversation&
// conv_q=…` answers the matching turn ids with bounded excerpts over the FULL
// scrubbed prompt/answer/ask text. Server state lives in TanStack (#23): the
// key extends `["sessions","conversation",sid]`, so the SSE bridge's prefix
// invalidation on a capture refetches it, staleTime Infinity, no polling and no
// stream of its own. Enabled only for a query of 2+ chars AND while the rail does
// NOT hold every turn (with all held the client-side find over the loaded
// excerpts is the lane). The query is debounced; the abort signal the query
// client hands the fetch discards a superseded request. The rows of the answer
// are never read: the find block alone is returned.

import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchConversationFind, type ConvFindResult } from "../api/sessions";
import { conversationKey } from "./useConversation";

export const FIND_MIN_CHARS = 2;
export const FIND_DEBOUNCE_MS = 250;

export const convFindKey = (sid: string | undefined, q: string, promptOnly: boolean, newest = false) =>
  [...conversationKey(sid), "find", q, promptOnly, newest] as const;

/** The query as the server will see it: trimmed, whitespace runs collapsed. */
export function normalizeFindQuery(q: string): string {
  return q.trim().split(/\s+/).filter(Boolean).join(" ");
}

export interface ConvFindState {
  /** idle = not asked (short query / all held / disabled); pending = debouncing or in flight. */
  status: "idle" | "pending" | "error" | "ok";
  result: ConvFindResult | undefined;
  /** The normalised query the result (or the pending request) is for. */
  q: string;
}

/** `newest`: which matches the server lists when there are more than its cap, the newest or the oldest. */
export function useConvFind(sid: string | undefined, query: string, promptOnly: boolean, enabled: boolean, newest = false): ConvFindState {
  const q = normalizeFindQuery(query);
  const asked = enabled && !!sid && q.length >= FIND_MIN_CHARS;
  // "" until the first debounce elapses: a query never fires on the keystroke that made it.
  const [debounced, setDebounced] = useState("");
  useEffect(() => {
    if (!asked) {
      setDebounced("");
      return;
    }
    const t = window.setTimeout(() => setDebounced(q), FIND_DEBOUNCE_MS);
    return () => window.clearTimeout(t);
  }, [q, asked]);
  const live = asked && debounced === q;
  const res = useQuery<ConvFindResult>({
    queryKey: convFindKey(sid, debounced, promptOnly, newest),
    enabled: live,
    staleTime: Infinity,
    retry: false,
    queryFn: ({ signal }) => fetchConversationFind(sid as string, { q: debounced, promptOnly, newest, signal }),
  });
  if (!asked) return { status: "idle", result: undefined, q };
  if (!live || res.isPending) return { status: "pending", result: undefined, q };
  if (res.isError) return { status: "error", result: undefined, q };
  return { status: "ok", result: res.data, q };
}
