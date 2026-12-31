// CONVREADER: the Conversation view's code reader, from data kb already serves. The kb is the
// session card's own corpus; its `code_url` and declared `code_repos` come off the shared `["kbs"]`
// query (no request of its own, none to kb-code), the commits' repo roots from the commit list the
// view already loads. In a terminal the copies of its repository are read too (useCopyRoots.ts). Memoised so the link context changes only when an input does.

import { useMemo } from "react";
import type { CommitOut } from "../../api/generated/CommitOut";
import { useKbs } from "../../hooks/useKbs";
import { useSessionCard } from "../../hooks/useSessionCard";
import { validCodeUrl } from "../../lib/linkifyCitations";
import { buildCodeReader } from "./codeReaderRoots";
import type { CodeReaderResolver } from "./convLinks";
import { useCopyRoots, type SessionPlace } from "./useCopyRoots";

export const REASON_NO_CODE_URL = "This corpus has no code reader (code_url is not set)";
export const REASON_NO_CODE_REPOS = "No code_repos map is declared for this corpus, so no repo is known";
export const REASON_KBS_ERROR = "The code reader settings could not be loaded";
export const REASON_NO_CORPUS = "This session has no captured corpus yet, so no code reader is known";

export interface ConvCodeReader {
  reader: CodeReaderResolver | undefined;
  /** Why there is no reader; undefined while it is still loading or when there is one. */
  reason: string | undefined;
}

/**
 * `enabled` gates BOTH requests (the card and the kbs list): ConvView passes `refsOn` so neither
 * starts before the first turns window is in hand, the same rule the file and commit lists follow.
 * `place`: the terminal it is read in; without one a file in a copy is known only when the copy is declared.
 */
export function useConvCodeReader(sid: string, commits: readonly CommitOut[] | undefined, enabled = true, place?: SessionPlace): ConvCodeReader {
  const { card } = useSessionCard(sid, { enabled });
  const kbs = useKbs({ enabled });
  const kb = card?.kb ?? "";
  const kbRow = kb ? kbs.data?.find((k) => k.name === kb) : undefined;
  const codeUrl = validCodeUrl(kbRow?.code_url);
  const codeRepos = kbRow?.code_repos;
  const kbsError = kbs.isError && kbs.data === undefined;
  const cardLoaded = card !== null;
  const kbsLoaded = kbs.data !== undefined;
  const wanted = enabled && codeUrl !== null && Object.keys(codeRepos ?? {}).length > 0 && ((place?.files?.length ?? 0) > 0 || (commits?.length ?? 0) > 0);
  const copies = useCopyRoots(place, wanted);
  return useMemo<ConvCodeReader>(() => {
    if (kbsError) return { reader: undefined, reason: REASON_KBS_ERROR };
    if (!cardLoaded || !kbsLoaded) return { reader: undefined, reason: undefined };
    if (!kb) return { reader: undefined, reason: REASON_NO_CORPUS };
    if (!codeUrl) return { reader: undefined, reason: REASON_NO_CODE_URL };
    const reader = buildCodeReader({ codeUrl, codeRepos, commits, copies });
    return reader ? { reader, reason: undefined } : { reader: undefined, reason: REASON_NO_CODE_REPOS };
  }, [kbsError, cardLoaded, kbsLoaded, kb, codeUrl, codeRepos, commits, copies]);
}
