// FXKEPT — the read side of the files kept in kb: `GET /api/terms/files/kept`, one
// page at a time (newest first, opaque cursor). Imperative fetch wrapped by
// the TanStack queries of `FromKb` and `YouSent`; the answer is metadata only, file
// bytes never pass through here. Same-origin, the terminal intent header, no
// token.

import { currentDaemonBase } from "../../api/base";
import type { KeptFilesAnswer } from "../../api/generated/KeptFilesAnswer";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import { driveError } from "../phone/driveApi";

/** The one cache key: the files corpus is global, not per terminal. */
export const KEPT_KEY = ["term", "files", "kept"] as const;
export const KEPT_STALE_MS = 30_000;
export const KEPT_PAGE = 50;
/** The server walks at most this many kept rows (`KEPT_ROWS_CAP`); more are cut oldest-first. */
export const KEPT_ROWS_CAP = 1000;
export const KEPT_NOT_CONFIGURED = "urn:kb:errors:terminal-files-not-configured";

/** So many files of one ended terminal are listed. */
export const KEPT_OF_TERM = 200;
/** The kept files of one terminal: below `KEPT_KEY`, so what refreshes the list refreshes it too. */
export const keptOfKey = (termId: string) => [...KEPT_KEY, "term", termId] as const;

/** `GET …/files/kept?limit=&cursor=&term=`. A non-2xx answer is a typed `DriveError`. */
export async function fetchKeptPage(cursor: string | null, signal?: AbortSignal, term?: string): Promise<KeptFilesAnswer> {
  const q = new URLSearchParams({ limit: String(term === undefined ? KEPT_PAGE : KEPT_OF_TERM) });
  if (term !== undefined) q.set("term", term);
  if (cursor !== null) q.set("cursor", cursor);
  const res = await fetch(`${currentDaemonBase()}/api/terms/files/kept?${q.toString()}`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await driveError(res);
  const a = (await res.json()) as Partial<KeptFilesAnswer>;
  return {
    items: Array.isArray(a.items) ? a.items : [],
    next_cursor: a.next_cursor ?? null,
    kb: a.kb ?? "",
    ...(a.truncated === true ? { truncated: true } : {}),
  };
}

const PREF_KEY = "kb.term.files.keepIndex";

/** The persisted "Index content when keeping in kb" choice; false when absent, corrupt or storage throws. */
export function readKeepIndexPref(): boolean {
  try {
    return globalThis.localStorage?.getItem(PREF_KEY) === "1";
  } catch {
    return false;
  }
}

export function writeKeepIndexPref(on: boolean): void {
  try {
    globalThis.localStorage?.setItem(PREF_KEY, on ? "1" : "0");
  } catch {
    // Storage is unavailable or full: the choice just does not persist.
  }
}
