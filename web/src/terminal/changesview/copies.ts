// The copies (git worktrees) of a terminal's repository: `GET /api/terms/{id}/copies`, its own folder first, then the
// main folder, then by last commit. The person chooses which one Changes shows. kb never says which of them a
// session worked in: it cannot know that.
//
// Key ["term","copies",termId]. No event says that a copy was made, so it is read when the tab opens and on Refresh.

import { useSyncExternalStore } from "react";
import { useQuery, type UseQueryResult } from "@tanstack/react-query";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import type { TermChangesPlace } from "../../api/generated/TermChangesPlace";
import type { TermCopies } from "../../api/generated/TermCopies";
import type { TermCopy } from "../../api/generated/TermCopy";
import { timeAgo } from "../../lib/time";
import { DriveError } from "../phone/driveError";
import { getTerm } from "../rail/changes/diffApi";

const STATES: readonly TermCopies["state"][] = ["listed", "not-a-repo", "no-git", "runner-too-old"];

function copyFrom(raw: unknown): TermCopy[] {
  const c = raw as Partial<TermCopy> | null;
  if (typeof c?.id !== "string" || typeof c.name !== "string" || typeof c.folder !== "string") return [];
  return [
    {
      id: c.id,
      name: c.name,
      folder: c.folder,
      main: c.main === true,
      own: c.own === true,
      branch: typeof c.branch === "string" ? c.branch : null,
      committed_at: typeof c.committed_at === "number" ? c.committed_at : null,
    },
  ];
}

/** Validate the wire answer; an unknown state is an error, never "no copies". */
export function parseCopies(raw: unknown): TermCopies {
  const o = raw as Partial<TermCopies> | null;
  const state = STATES.find((s) => s === o?.state);
  if (!o || state === undefined || !Array.isArray(o.copies)) throw new DriveError(502, null, "The list of copies was not understood.");
  return {
    state,
    copies: o.copies.flatMap(copyFrom),
    more: typeof o.more === "number" ? o.more : 0,
    ...(typeof o.sub === "string" ? { sub: o.sub } : {}),
  };
}

export function useCopies(termId: string, enabled = true): UseQueryResult<TermCopies> {
  return useQuery<TermCopies>({
    queryKey: ["term", "copies", termId],
    queryFn: async ({ signal }) => parseCopies(await getTerm(termId, "copies", signal)),
    enabled: enabled && termId !== "",
    staleTime: 0,
    retry: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
}

/** The copies other than the terminal's own. */
export const otherCopies = (a: TermCopies | undefined): readonly TermCopy[] => (a?.copies ?? []).filter((c) => !c.own);

/** What a place is called: the main folder has no name of its own here. */
export const placeName = (c: Pick<TermCopy, "name" | "main">): string => (c.main ? "main folder" : c.name);

/** The name of the terminal's own place, with the folder below it where it started. */
export function ownName(a: TermCopies | undefined): string {
  const own = a?.copies.find((c) => c.own);
  const name = own === undefined ? "this session's folder" : placeName(own);
  return a?.sub === undefined ? name : `${name}, ${a.sub}`;
}

/** The second line of a choice: what tells two copies apart. */
export function copyFacts(c: TermCopy, nowMs: number): string {
  return [
    ...(c.own ? ["started here"] : []),
    ...(c.branch === null ? ["on no branch"] : c.branch === c.name ? [] : [`branch ${c.branch}`]),
    ...(c.committed_at === null ? [] : [`last commit ${timeAgo(c.committed_at, nowMs)}`]),
  ].join(", ");
}

/** Where else the work may be, for a place without changes; null when there is no other place. */
export function elsewhereWords(a: TermCopies | undefined, copy: string | null): string | null {
  const here = a?.copies.find((c) => (copy === null ? c.own : c.id === copy));
  const others = (a?.copies ?? []).filter((c) => c !== here);
  if (others.length === 0) return null;
  if (here?.main === true) return "The work may be in a copy.";
  return others.every((c) => c.main) ? "The work may be in the main folder." : "The work may be in another copy.";
}

/** How many files the list has, counting those of a folder that is one entry; `atLeast` when git said there are more. */
function changedFiles(a: TermChangesAnswer): { n: number; atLeast: boolean } {
  return { n: a.files.reduce((n, f) => n + Math.max(1, f.count ?? 1), a.more + a.unnamed), atLeast: a.truncated || a.more > 0 };
}

const many = (n: number, one: string): string => (n === 1 ? `1 ${one}` : `${n} ${one}s`);

/** What the line says of the commits; nothing where there is nothing to count from. */
function commitWords(p: TermChangesPlace): string[] {
  if (p.default_branch) return p.commits === null || p.commits === 0 ? [] : [`${many(p.commits, "commit")} not in the remote ${p.branch ?? "one"}`];
  // A folder on its own branch without a main one has nothing to count from; only a copy left somewhere.
  if (p.commits === null) return p.main ? [] : ["number of commits not known"];
  return [p.commits === 0 ? "no commits of its own" : many(p.commits, "commit")];
}

/**
 * "Branch login-page: 3 commits, 2 files not committed." of an answer against the last commit. A number that is not
 * known is said to be, never left to read as none. `sub`: only that folder of the place was looked at.
 */
export function placeLine(a: TermChangesAnswer, sub?: string): string {
  const p = a.place;
  const { n, atLeast } = changedFiles(a);
  const where = sub === undefined ? "" : ` in ${sub}`;
  const commits = p === undefined ? [] : commitWords(p);
  const files = n === 0 ? `everything${where} is committed` : `${atLeast ? "at least " : ""}${many(n, "file")}${where} not committed`;
  const text = [...commits, files].join(", ");
  if (p === undefined) return `${text.charAt(0).toUpperCase()}${text.slice(1)}.`;
  return `${p.branch === null ? "On no branch" : `Branch ${p.branch}`}: ${text}.`;
}

const allCommitted = (a: TermChangesAnswer): boolean => changedFiles(a).n === 0 && !a.truncated;

/** Nothing was done here: all is committed, and the branch has no commit of its own. */
export function nothingHere(a: TermChangesAnswer): boolean {
  return allCommitted(a) && a.place?.commits === 0;
}

/**
 * The line of the place that is shown, `copy` or the terminal's own folder, with where else to look when nothing is
 * to be seen there. On a main branch without a remote the work may be in its commits, so that is not "no changes".
 */
export function placeWords(a: TermChangesAnswer, copies: TermCopies | undefined, copy: string | null): string {
  const line = placeLine(a, copy === null ? copies?.sub : undefined);
  const nothing = nothingHere(a);
  const elsewhere = nothing || (allCommitted(a) && a.place?.default_branch === true && a.place.commits === null) ? elsewhereWords(copies, copy) : null;
  return elsewhere === null ? line : `${nothing ? "No changes here." : line} ${elsewhere}`;
}

// Which copy the Changes tab shows, by terminal: as long as the page lives, so that another tab of the panel and back
// changes nothing. A page load begins at the terminal's own folder.
const chosen = new Map<string, TermCopy>();
const readers = new Set<() => void>();

export function chooseCopy(termId: string, copy: TermCopy | null): void {
  if (copy === null || copy.own) chosen.delete(termId);
  else chosen.set(termId, copy);
  for (const reader of [...readers]) reader();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => void readers.delete(reader);
}

/** Null: the terminal's own folder. */
export function useChosenCopy(termId: string): TermCopy | null {
  return useSyncExternalStore(subscribe, () => chosen.get(termId) ?? null);
}
