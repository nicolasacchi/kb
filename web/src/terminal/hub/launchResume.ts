// HUBLAUNCH — the pure rules behind the LaunchDialog's older sessions and its
// cwd suggestions. No React, no network.

import type { SessionRow } from "../../api/generated/SessionRow";
import { validateCwd } from "../../lib/termLaunch";

/// Mirrors `is_plain_token` in the runner's `profiles/mod.rs`: length 1 to
/// 128, first char ASCII alphanumeric, the rest ASCII alphanumeric or one of
/// `.` `_` `:` `-`. A session id that fails this can never be a resume tail.
export function isPlainResumeToken(s: string): boolean {
  return /^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$/.test(s);
}

/// Why a session cannot be gone on with from the web, or `null` when it can.
/// Its tool, its folder and the tool's own copy of it may all be gone: kb has one
/// (`resumeHarnesses`), and the launcher asks for what is missing.
export function resumeRefusal(row: Pick<SessionRow, "session_id">): string | null {
  return isPlainResumeToken(row.session_id) ? null : "this session's id cannot be resumed";
}

/// The rows of the older sessions that can be offered. Order is preserved.
export function resumableRows<T extends SessionRow>(rows: readonly T[]): T[] {
  return rows.filter((r) => resumeRefusal(r) === null);
}

/// Where to go on with a session: in its own folder, unless it has none or the
/// runner said that it is `gone`. Then the one of `known` with its project's name,
/// or "" for the operator to choose.
export function resumeFolder(
  row: Pick<SessionRow, "cwd" | "project_slug">,
  known: readonly (string | null | undefined)[],
  gone: string | null = null,
): string {
  const ok = (c: string | null | undefined): c is string => !!c && c !== gone && validateCwd(c) === null;
  if (ok(row.cwd)) return row.cwd;
  const name = row.project_slug;
  return known.find((c): c is string => ok(c) && !!name && c.split("/").pop() === name) ?? "";
}

export type CwdGroup = { group: string; cwd: string };

/// One suggestion per project: the cwd of the most recent session (largest
/// `started_at`) of each `project_key` (falling back to `folder`). Rows with
/// no usable cwd are ignored. Output is most-recent-first.
export function groupCwdsByProject(rows: readonly SessionRow[]): CwdGroup[] {
  const best = new Map<string, SessionRow>();
  for (const r of rows) {
    if (!r.cwd || validateCwd(r.cwd) !== null) continue;
    const key = r.project_key || r.folder || r.cwd;
    const cur = best.get(key);
    if (!cur || r.started_at > (cur.started_at ?? 0)) best.set(key, r);
  }
  return [...best.entries()]
    .sort((a, b) => b[1].started_at - a[1].started_at)
    .map(([group, r]) => ({ group, cwd: r.cwd as string }));
}
