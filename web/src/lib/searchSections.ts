import type { SearchHit } from "../api/client";
import { kindOf, type CorpusRow } from "./corpora";

/** One section of a search in all corpora: its heading and its hits. */
export type SearchSection = { key: string; title: string; hits: SearchHit[] };

/** A hit of an older daemon can come without its corpus. */
export const hitKb = (h: SearchHit): string => h.kb ?? "(unknown)";

/** One section per corpus, most hits first, so the most relevant corpus leads. */
export function groupByKb(hits: readonly SearchHit[]): SearchSection[] {
  const m = new Map<string, SearchHit[]>();
  for (const h of hits) {
    const k = hitKb(h);
    const arr = m.get(k);
    if (arr) arr.push(h);
    else m.set(k, [h]);
  }
  return [...m.entries()]
    .map(([kb, hs]) => ({ key: `kb:${kb}`, title: kb, hits: hs }))
    .sort((a, b) => b.hits.length - a.hits.length);
}

export const MEMORIES_KEY = "kind:memory";
export const SESSIONS_KEY = "kind:sessions";

/**
 * The sections of a search in all corpora: the corpora of documents (and files)
 * first, then ONE section with every memory and one with every session, both in
 * the order the server gave. A corpus nobody knows counts as documents.
 * `transcripts`: the person asked for session transcripts, so every hit is one,
 * wherever it is kept.
 *
 * The page draws these and takes the keyboard's positions from them too, so the
 * two cannot disagree. A section's title is not a corpus name: a link or a
 * record of the search uses the hit's own `kb`.
 */
export function searchSections(
  hits: readonly SearchHit[],
  kbs: readonly CorpusRow[],
  transcripts = false,
): SearchSection[] {
  const kinds = new Map(kbs.map((k) => [k.name, kindOf(k)]));
  const documents: SearchHit[] = [];
  const memories: SearchHit[] = [];
  const sessions: SearchHit[] = [];
  for (const h of hits) {
    const kind = transcripts ? "sessions" : kinds.get(hitKb(h));
    (kind === "memory" ? memories : kind === "sessions" ? sessions : documents).push(h);
  }
  const out = groupByKb(documents);
  if (memories.length > 0) out.push({ key: MEMORIES_KEY, title: "Memories", hits: memories });
  if (sessions.length > 0) out.push({ key: SESSIONS_KEY, title: "Sessions", hits: sessions });
  return out;
}
