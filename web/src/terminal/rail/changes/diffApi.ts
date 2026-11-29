// CHGDIFF — the Changes tab's per-file diff client: `GET /api/terms/{id}/diff?path=`.
// Same-origin, the terminal intent header, no token. The answer is the typed
// state of the runner's `fs_diff` (plus the relay's own `runner-too-old`).
// Expected states are 200s; only a refusal or an outage is a DriveError.
// Diff text is data: nothing here builds HTML.

import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../../api/terms";
import { DriveError, driveError, url } from "../../phone/driveApi";

export type DiffState =
  | "diff"
  | "clean"
  | "untracked"
  | "binary"
  | "too-large"
  | "not-a-repo"
  | "no-git"
  | "path-not-found"
  | "runner-too-old";

export interface FileDiff {
  state: DiffState;
  /** The unified diff text; present only for `diff`. */
  diff?: string;
  /** Diff size (`diff`) or the bytes seen before the cap (`too-large`). */
  bytes: number;
  truncated: boolean;
}

const STATES: readonly DiffState[] = [
  "diff",
  "clean",
  "untracked",
  "binary",
  "too-large",
  "not-a-repo",
  "no-git",
  "path-not-found",
  "runner-too-old",
];

/** Validate the wire answer; an unknown state is an error, never a guess. */
export function parseFileDiff(raw: unknown): FileDiff {
  const o = raw as { state?: unknown; diff?: unknown; bytes?: unknown; truncated?: unknown } | null;
  if (!o || typeof o.state !== "string" || !STATES.includes(o.state as DiffState)) {
    throw new DriveError(502, null, "The diff answer was not understood.");
  }
  const out: FileDiff = {
    state: o.state as DiffState,
    bytes: typeof o.bytes === "number" ? o.bytes : 0,
    truncated: o.truncated === true,
  };
  if (typeof o.diff === "string") out.diff = o.diff;
  return out;
}

export async function fetchFileDiff(termId: string, path: string, signal?: AbortSignal): Promise<FileDiff> {
  const res = await fetch(`${url(termId, "diff")}?path=${encodeURIComponent(path)}`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    cache: "no-store",
    signal,
  });
  if (!res.ok) throw await driveError(res);
  return parseFileDiff(await res.json());
}
