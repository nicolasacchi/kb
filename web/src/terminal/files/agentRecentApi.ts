// FILERECENT — the client of `GET …/ls?recent=1`: the files the agent wrote in
// the terminal's launch working directory since the terminal started, newest
// first. Same-origin, the terminal intent header, no token. Downloads of a row
// go through the existing `downloadFile` (root `cwd`); nothing here builds HTML.

import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import { driveError, url } from "../phone/driveApi";

export async function listRecent(termId: string, signal?: AbortSignal): Promise<TermRecentAnswer> {
  const res = await fetch(`${url(termId, "ls")}?recent=1`, {
    headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal,
  });
  if (!res.ok) throw await driveError(res);
  const d = (await res.json()) as Partial<TermRecentAnswer>;
  // The wire is data: a row without a string path or name is dropped, never rendered.
  const entries = Array.isArray(d.entries) ? d.entries.filter((e) => typeof e?.path === "string" && typeof e?.name === "string") : [];
  return { since_unix: d.since_unix ?? 0, entries, truncated: d.truncated === true, skipped: d.skipped ?? 0 };
}

/** The directory part of a relative `/`-joined path (empty at the top level). */
export function dirOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

/** "Listed now", "Listed 2m ago", "Listed 3h ago" from the age in milliseconds. */
export function freshness(ageMs: number): string {
  const s = Math.max(0, Math.floor(ageMs / 1000));
  if (s < 60) return "Listed now";
  const m = Math.floor(s / 60);
  if (m < 60) return `Listed ${m}m ago`;
  return `Listed ${Math.floor(m / 60)}h ago`;
}
