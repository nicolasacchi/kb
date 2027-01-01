// T21 - the transcript's picture REFERENCES for the Images strip.
//
// kb stores references only (T20): an `Item::Image` in `session-view/1`
// carries a mime and, when the transcript named one, the sha256 of the
// picture. This module reads them out of `GET /api/sessions/{sid}/view`
// (turns only) and keeps ONLY the small refs in the query cache: no picture
// bytes ever enter TanStack (invariant #23); the bytes, when kb can serve
// them at all, come through `MediaCache` as blob URLs held in memory.

import { useQuery } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import type { SessionViewResponse } from "../api/generated/SessionViewResponse";
import { turnFiles, type TurnFiles } from "./files/forYou";

/** One picture a transcript turn refers to. */
export interface TranscriptImageRef {
  mime: string;
  /** sha256 of the picture's bytes when the transcript named one. */
  sha256: string | null;
  /** The stable `t-<uuid12>` id of the turn that carries it. */
  turnId: string;
  /** The turn's RFC 3339 timestamp, when it has one. */
  ts: string | null;
}

const SHA256_RE = /^[0-9a-f]{64}$/;

/** Every `Item::Image` of `view`, in turn order. */
export function extractImageRefs(view: Partial<SessionViewResponse>): TranscriptImageRef[] {
  const out: TranscriptImageRef[] = [];
  for (const turn of view.turns ?? []) {
    for (const item of turn.items) {
      if (item.item !== "Image") continue;
      out.push({
        mime: item.mime,
        sha256: item.sha256 !== null && SHA256_RE.test(item.sha256) ? item.sha256 : null,
        turnId: turn.id,
        ts: turn.ts,
      });
    }
  }
  return out;
}

/** What is kept of one read of a conversation: its pictures, and what `files/forYou.ts` needs of each turn. */
export interface SessionReading {
  readonly images: TranscriptImageRef[];
  readonly turns: TurnFiles[];
  /** kb has not saved this session: nothing to say of it, which is not the same as nothing in it. */
  readonly unsaved?: true;
}

const UNSAVED: SessionReading = { images: [], turns: [], unsaved: true };

/** `turns`: `all`, or so many of the last ones. A session that was not saved yet has none. */
export async function fetchSessionReading(sid: string, turns: "all" | number, signal?: AbortSignal): Promise<SessionReading> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sid)}/view?fields=turns&turns=${turns}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (r.status === 404) return UNSAVED;
  if (!r.ok) throw new Error(`session view: HTTP ${r.status}`);
  const view = (await r.json()) as Partial<SessionViewResponse>;
  return { images: extractImageRefs(view), turns: turnFiles(view.turns ?? []) };
}

// A capture of the session marks this stale for the next mount (the read is the
// whole transcript, so the bridge never refetches it under the operator); no new
// SSE kind and no refetch interval (#23).
export const SESSION_IMAGES_KEY = (sid: string) => ["sessions", "images", sid] as const;

const reading = (sid: string) =>
  ({
    queryKey: SESSION_IMAGES_KEY(sid),
    queryFn: ({ signal }: { signal: AbortSignal }) => fetchSessionReading(sid, "all", signal),
    staleTime: Infinity,
  }) as const;

/** The whole conversation, once. Not enabled, it gives what an earlier read left. */
export function useSessionReading(sid: string, enabled: boolean) {
  return useQuery({ ...reading(sid), enabled: enabled && sid !== "" });
}

/** The end of the conversation holds so many turns: more than an agent's steps in most answers. */
export const END_TURNS = 60;

/**
 * The end of the conversation. A child of the conversation's key, so a capture refreshes it while it is on the page
 * (`api/queryClient.ts`).
 */
export function useSessionEnd(sid: string, enabled: boolean) {
  return useQuery({
    queryKey: ["sessions", "conversation", sid, "files"] as const,
    queryFn: ({ signal }) => fetchSessionReading(sid, END_TURNS, signal),
    staleTime: Infinity,
    enabled: enabled && sid !== "",
  });
}

export function useSessionImageRefs(
  sid: string,
  enabled: boolean,
): { refs: TranscriptImageRef[]; loading: boolean; error: string | null } {
  const q = useSessionReading(sid, enabled);
  return {
    refs: q.data?.images ?? [],
    loading: enabled && q.isPending,
    error: q.error ? String(q.error) : q.data?.unsaved ? "This session was not saved yet." : null,
  };
}
