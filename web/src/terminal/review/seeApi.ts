// The requests behind "To see" on a card of the To review page. No route of its own: the runner's listing of what
// changed in the terminal's folder, the documents that carry the session's id, a file of the folder, and a picture of
// the conversation. Names and paths are data: they go into a query as they are and are never made into HTML.

import { currentDaemonBase } from "../../api/base";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import { listRecent } from "../files/agentRecentApi";
import { MediaCache, type MediaCacheOptions } from "../gfx/media";
import { url } from "../phone/driveApi";
import { fetchKnowledgeMemories } from "../rail/knowledge/knowledgeApi";
import type { SeeLooked, SeePicture, SeeShown } from "./toSeeModel";

/** A larger picture is not loaded for a preview, only when it is opened. */
export const PICTURE_MAX = 3 * 1024 * 1024;
/** So much of a text is shown; the rest is in the download. */
export const TEXT_MAX = 512 * 1024;
/** A web page is drawn whole or not at all, and often carries its pictures with it. */
export const PAGE_MAX = 4 * 1024 * 1024;

export interface SeeAnswer {
  /** Null when the runner did not say: an old one cannot. */
  readonly recent: TermRecentAnswer | null;
  readonly docs: readonly SessionMemoryHit[];
}

/** The route also lists what the session told kb to remember; that is no document. */
export const isDocument = (d: Partial<SessionMemoryHit> | null): d is SessionMemoryHit =>
  typeof d?.kb === "string" && typeof d.id === "string" && typeof d.title === "string" && typeof d.source_relative === "string" && d.kb_salience == null;

/** Both lists, each empty when it could not be read: the row is an extra and says nothing of a failure. */
export async function readToSee(termId: string, sid: string, signal?: AbortSignal): Promise<SeeAnswer> {
  const [recent, docs] = await Promise.all([
    listRecent(termId, signal).catch(() => null),
    fetchKnowledgeMemories(sid, signal).then(
      (lane) => (lane.kind === "ok" && Array.isArray(lane.data.memories) ? lane.data.memories.filter(isDocument) : []),
      () => [],
    ),
  ]);
  // A read that was given up is no answer to keep.
  if (signal?.aborted) throw signal.reason;
  return { recent, docs };
}

/** Where a file of the terminal's folder is read. */
export const folderHref = (termId: string, path: string): string => `${url(termId, "file")}?root=cwd&path=${encodeURIComponent(path)}`;

export const pictureHref = (termId: string, e: SeePicture | SeeShown | SeeLooked): string =>
  e.kind === "picture" ? folderHref(termId, e.path) : `${currentDaemonBase()}/api/terms/media/${e.sha}`;

export interface SeePictures {
  /** Keyed by the picture's address. */
  readonly media: MediaCache;
  /** The operator opened it: it is loaded whatever its size, and asked for again if it could not be read before. */
  open: (href: string) => void;
}

/**
 * The pictures of one card, held in memory until the card goes. One whose size only the answer itself tells is given
 * up before its bytes are read when it is over `max`.
 */
export function makePictures(opts: MediaCacheOptions = {}, max: number = PICTURE_MAX): SeePictures {
  const opened = new Set<string>();
  const get = opts.fetchImpl ?? ((input: RequestInfo | URL, init?: RequestInit) => globalThis.fetch(input, init));
  const fetchImpl = (async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const res = await get(input, init);
    if (!res.ok || opened.has(String(input)) || !(Number(res.headers.get("Content-Length")) > max)) return res;
    res.body?.cancel().catch(() => undefined);
    return new Response(null, { status: 415 });
  }) as typeof fetch;
  const media = new MediaCache({ ...opts, fetchImpl, source: (href) => href });
  return {
    media,
    open: (href) => {
      opened.add(href);
      if (media.peek(href) === "missing") media.forget(href);
    },
  };
}
