// BINDFIX — which session a terminal is bound to, and how far to trust it.
// Pure (no React, no fetching). `session_id` is the verified binding (a beat
// the daemon matched to the pane). `session_hint` is the server's cwd guess
// after a restart: same harness and exactly the same cwd, derived per request,
// never verified, replaced by the first verified beat. The SPA uses a hint
// ONLY to READ (rail tabs, status chips) and always labels it "presumed"; no
// write, resume token or notification ever takes its sid: those stay on the
// terminal id, the project, or the verified `row.session_id`.

import type { TermRow } from "../api/terms";
import { validProject } from "./prompts/promptsModel";

export interface TermBinding {
  /** The session to READ from: verified, or (when `presumed`) the server's cwd guess. */
  sid?: string;
  /** True when `sid` is only the server's guess (`session_hint`), never verified. */
  presumed: boolean;
  /** The terminal's own working directory (the source of its project when the server names none). */
  cwd?: string;
  /** The project the server names by that directory (`project_slug`): the main folder's, for a copy. */
  project?: string;
}

export function resolveBinding(
  row: Pick<TermRow, "session_id" | "session_hint" | "cwd" | "project_slug"> | undefined,
): TermBinding {
  if (!row) return { presumed: false };
  const cwd = typeof row.cwd === "string" && row.cwd !== "" ? row.cwd : undefined;
  const project = validProject(row.project_slug) ?? undefined;
  if (typeof row.session_id === "string" && row.session_id !== "") return { sid: row.session_id, presumed: false, cwd, project };
  const h = row.session_hint;
  if (h && h.via === "cwd" && typeof h.session_id === "string" && h.session_id !== "") {
    return { sid: h.session_id, presumed: true, cwd, project };
  }
  return { presumed: false, cwd, project };
}

/** The last path segment of a cwd, trailing slashes trimmed (the server's `derive_project` rule). */
export function cwdBasename(cwd: string | null | undefined): string | null {
  if (typeof cwd !== "string") return null;
  const t = cwd.replace(/\/+$/, "");
  const base = t.slice(t.lastIndexOf("/") + 1);
  return base === "" ? null : base;
}

/** The project slug a terminal's own cwd names, or null when that is not a valid slug. */
export function cwdProject(cwd: string | null | undefined): string | null {
  return validProject(cwdBasename(cwd));
}

/** The project of a terminal by its folder alone: as the server names it, else the folder's own name. */
export function folderProject(at: { project?: string | null; cwd?: string | null }): string | null {
  return validProject(at.project) ?? cwdProject(at.cwd);
}

/**
 * The project a terminal's board and prompt queue address when the server names none. A presumed binding
 * NEVER takes its project from the guessed session (the cwd is the terminal's
 * own fact); a verified one prefers the session card's slug (a live-only card
 * names the cwd basename), falling back to the cwd.
 */
export function projectFor(args: { presumed: boolean; cardSlug?: string | null; cwd?: string | null }): string | null {
  if (args.presumed) return cwdProject(args.cwd);
  const slug = typeof args.cardSlug === "string" && args.cardSlug !== "" ? args.cardSlug : cwdBasename(args.cwd);
  return validProject(slug);
}
