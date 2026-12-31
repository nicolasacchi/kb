// The copies (git worktrees) of the repository a session's terminal is in, for the links of its conversation: which
// folder is a copy of which main folder, and in the copies the session touched what is not committed.
//
// Key ["term","copyroots",termId,filesAt]: read once for each file list of the session, which every save makes anew. No
// stream and no interval. It is another entry than the lists of Changes, which stay on screen until the reader asks.

import { keepPreviousData, useQuery } from "@tanstack/react-query";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import { fetchChanges } from "../changesview/changesApi";
import { parseCopies } from "../changesview/copies";
import { getTerm } from "../rail/changes/diffApi";
import type { CopyRoot } from "./codeReaderRoots";

/** In at most so many copies git is asked what is not committed. */
const COPIES_READ = 5;

export interface SessionPlace {
  termId: string;
  files: readonly SessionFileOut[] | undefined;
  /** When that list was read. */
  filesAt: number;
}

/** The paths of a complete list; undefined when it may leave a file out. */
function allOf(a: TermChangesAnswer): readonly string[] | undefined {
  return a.state === "listed" && !a.truncated && a.more === 0 && a.unnamed === 0 ? a.files.map((f) => f.path) : undefined;
}

export async function readCopyRoots(termId: string, paths: readonly string[], signal?: AbortSignal): Promise<CopyRoot[]> {
  const { copies } = parseCopies(await getTerm(termId, "copies", signal));
  const main = copies.find((c) => c.main);
  if (main === undefined) return [];
  const roots: CopyRoot[] = [];
  let read = 0;
  for (const c of copies) {
    if (c.main) continue;
    let uncommitted: readonly string[] | undefined;
    if (c.branch !== null && read < COPIES_READ && paths.some((p) => p.startsWith(`${c.folder}/`))) {
      read += 1;
      // One that cannot be read is not known; the others still are.
      uncommitted = await fetchChanges(termId, "head", c.id, signal).then(allOf, () => undefined);
    }
    roots.push({ folder: c.folder, main: main.folder, branch: c.branch, uncommitted });
  }
  return roots;
}

/** Undefined while they are read, when they cannot be, and without a terminal. */
export function useCopyRoots(place: SessionPlace | undefined, on: boolean): readonly CopyRoot[] | undefined {
  const termId = place?.termId ?? "";
  return useQuery<CopyRoot[]>({
    queryKey: ["term", "copyroots", termId, place?.filesAt ?? 0],
    queryFn: ({ signal }) =>
      readCopyRoots(
        termId,
        (place?.files ?? []).map((f) => f.path),
        signal,
      ),
    enabled: on && termId !== "",
    staleTime: Infinity,
    retry: false,
    // While the next list is read the links stay as they are.
    placeholderData: keepPreviousData,
  }).data;
}
