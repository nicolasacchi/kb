// CHGDIFF — the per-file diff client of the Changes tab and of Review changes:
// `GET /api/terms/{id}/diff?path=`, with `&base=` when the caller names what to compare with
// and `&copy=` when it reads another copy of the repository (`changesview/copies.ts`).
// Same-origin, the terminal intent header, no token. The answer is the typed
// state of the runner's `fs_diff` (plus the relay's own `runner-too-old`).
// Expected states are 200s; only a refusal or an outage is a DriveError.
// Diff text is data: nothing here builds HTML.

import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../../api/terms";
import { DriveError, driveError, url } from "../../phone/driveApi";

/** What a terminal's folder is compared with: the last commit, or where its branch left the main one. */
export type ChangesBase = "head" | "branch";

export type DiffState =
  | "diff"
  | "clean"
  | "untracked"
  | "binary"
  | "too-large"
  | "not-a-repo"
  | "no-git"
  | "path-not-found"
  | "no-base"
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
  "no-base",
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

/** A terminal's GET with the intent header; a refusal or an outage is a DriveError. */
export async function getTerm(termId: string, op: string, signal?: AbortSignal): Promise<unknown> {
  const res = await fetch(url(termId, op), {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    cache: "no-store",
    signal,
  });
  if (!res.ok) throw await driveError(res);
  return res.json();
}

export async function fetchFileDiff(termId: string, path: string, signal?: AbortSignal, base?: ChangesBase, copy?: string): Promise<FileDiff> {
  const query = `path=${encodeURIComponent(path)}${base === undefined ? "" : `&base=${base}`}${copy === undefined ? "" : `&copy=${copy}`}`;
  return parseFileDiff(await getTerm(termId, `diff?${query}`, signal));
}
