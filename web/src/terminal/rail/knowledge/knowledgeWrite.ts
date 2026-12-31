// KNOWACT — the two writes of the Knowledge tab, both through routes that
// already exist: `POST /api/kb/{kb}/artifacts` (what `kb remember` calls) and
// `POST /api/kb/{kb}/review/{id}/comments` carrying a `[kb-flag] ` body (what
// `kb memory flag` files). No React here; every function is pure or a single
// fetch. The target ladder mirrors the CLI's `pick_memory_target`.

import { currentDaemonBase } from "../../../api/base";
import { addComment, ApiError, deriveMemoryTitle } from "../../../api/client";
import type { KbSummary } from "../../../api/generated/KbSummary";

/** The prefix `kb_core::memory::FLAG_COMMENT_PREFIX` recognises. */
export const FLAG_PREFIX = "[kb-flag] ";
export const SUMMARY_MAX = 200;
export const REASON_MAX = 280;

export class KnowledgeWriteError extends Error {
  readonly status: number;
  /** `already-flagged` when an open flag exists and nothing was written. */
  readonly code?: "already-flagged";
  constructor(status: number, detail: string, code?: "already-flagged") {
    super(detail);
    this.name = "KnowledgeWriteError";
    this.status = status;
    this.code = code;
  }
}

// ---- project slug ----------------------------------------------------------

/** Lowercase, every run of non-alphanumerics becomes one `-`, trimmed (the CLI's `repo_slug`). */
export function slugify(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
}

/** Last non-empty path segment of a directory, slugified; "" when none. */
export function cwdSlug(cwd: string | undefined): string {
  if (!cwd) return "";
  const parts = cwd.split(/[\\/]+/).filter((p) => p !== "");
  return slugify(parts[parts.length - 1] ?? "");
}

export type ProjectSlug = { kind: "slug"; slug: string } | { kind: "unknown"; reason: string };

/**
 * The project the terminal belongs to. The working directory's folder name is
 * the primary signal. A session's `project_key` is a lossy path slug
 * (`-home-x-proj`), so it is only a fallback: it names a project only when it
 * equals or ends with `-<name>` for EXACTLY ONE candidate corpus (a
 * `memory-<name>` project corpus or a kb called `<name>`). Zero or several
 * matches never guess.
 */
export function resolveProjectSlug(input: {
  cwd?: string;
  projectKey?: string | null;
  kbs: readonly KbSummary[];
}): ProjectSlug {
  const fromCwd = cwdSlug(input.cwd);
  if (fromCwd !== "") return { kind: "slug", slug: fromCwd };
  const key = (input.projectKey ?? "").trim().toLowerCase();
  if (key === "") return { kind: "unknown", reason: "The project is not known yet" };
  const names = new Set<string>();
  for (const k of input.kbs) {
    if (k.memory_scope === "project" && k.name.startsWith("memory-") && k.name.length > "memory-".length) {
      names.add(k.name.slice("memory-".length));
    } else if (k.memory_scope == null) {
      names.add(k.name);
    }
  }
  const hits = [...names].filter((n) => n !== "" && (key === n || key.endsWith(`-${n}`)));
  if (hits.length === 1) return { kind: "slug", slug: hits[0] };
  return {
    kind: "unknown",
    reason: hits.length === 0 ? "Could not tell which project this session belongs to" : "More than one project matches this session",
  };
}

// ---- target ladder ---------------------------------------------------------

export interface RememberTarget {
  kind: "ok";
  kb: string;
  scope: "project" | "global";
  linked_kbs: string[];
  /** Only for a plain global target: the project, whose name the memory gets as its tag. */
  project?: string;
  caption: string;
}
export type RememberTargetResult = RememberTarget | { kind: "none"; reason: string };

/**
 * Where a new memory lands. (a) a corpus named exactly `memory-<slug>` with
 * `memory_scope === "project"` wins; (b) else the single global corpus (the
 * one called `memory` when several exist, as the CLI prefers it), linked to a
 * kb named exactly `<slug>` when one exists, else plain global; (c) none.
 */
export function resolveRememberTarget(kbs: readonly KbSummary[], slug: string | undefined): RememberTargetResult {
  if (!slug) return { kind: "none", reason: "The project is not known yet" };
  const project = `memory-${slug}`;
  if (kbs.some((k) => k.name === project && k.memory_scope === "project")) {
    return { kind: "ok", kb: project, scope: "project", linked_kbs: [], caption: `Will save to ${project} (project)` };
  }
  const globals = kbs.filter((k) => k.memory_scope === "global").map((k) => k.name);
  let kb: string | undefined;
  if (globals.includes("memory")) kb = "memory";
  else if (globals.length === 1) kb = globals[0];
  if (kb === undefined) {
    return {
      kind: "none",
      reason: globals.length === 0 ? "No memory corpus is configured" : "Several global memory corpora exist; use the kb CLI to choose",
    };
  }
  if (kbs.some((k) => k.name === slug)) {
    return { kind: "ok", kb, scope: "global", linked_kbs: [slug], caption: `Will save to ${kb}, linked to ${slug}` };
  }
  return { kind: "ok", kb, scope: "global", linked_kbs: [], project: slug, caption: `Will save to ${kb} (shared), tagged ${slug}` };
}

// ---- remember --------------------------------------------------------------

export interface IngestWire {
  title: string;
  body: string;
  summary: string;
  session_id?: string;
  global: boolean;
  linked_kbs: string[];
  tags?: string[];
  author: "you";
}

/**
 * The ONE place the wire's `(global, linked_kbs)` comes from, so the caption the
 * operator reads and the body that is sent cannot disagree. Parity with the CLI's
 * `resolve_visibility` (kb-cli memory.rs): with nothing linked the wire says
 * `global: true`, INCLUDING for a `memory-<slug>` project corpus (the CLI's
 * `resolve_memory_kb` returns no auto-link there, so it falls to the default
 * `(true, [])`; the corpus itself, not the flag, scopes such a memory). A target
 * linked to the project kb is `(false, [kb])`. The cross-project
 * acknowledgement is a separate question, see `isPlainGlobal`.
 */
export function visibilityFor(target: Pick<RememberTarget, "scope" | "linked_kbs">): { global: boolean; linked_kbs: string[] } {
  const linked = [...target.linked_kbs];
  return { global: linked.length === 0, linked_kbs: linked };
}

/** A global-scope corpus with nothing linked: other projects can get it too, so it needs the explicit ack. */
export function isPlainGlobal(target: Pick<RememberTarget, "scope" | "linked_kbs">): boolean {
  return target.scope === "global" && target.linked_kbs.length === 0;
}

export function rememberBody(input: { text: string; summary: string; sid?: string; target: RememberTarget }): IngestWire {
  const vis = visibilityFor(input.target);
  const text = input.text.trim();
  const out: IngestWire = {
    title: deriveMemoryTitle(text),
    body: text,
    summary: input.summary.trim(),
    global: vis.global,
    linked_kbs: vis.linked_kbs,
    author: "you",
  };
  if (input.sid) out.session_id = input.sid;
  // Recall leaves out a shared memory whose tags fit neither the project nor the question.
  if (input.target.project) out.tags = [input.target.project];
  return out;
}

async function failure(r: Response): Promise<KnowledgeWriteError> {
  let detail = "";
  try {
    const j = (await r.json()) as { detail?: unknown; title?: unknown } | null;
    if (j && typeof j.detail === "string" && j.detail !== "") detail = j.detail;
    else if (j && typeof j.title === "string") detail = j.title;
  } catch {
    // Unreadable body: fall through to the status line.
  }
  return new KnowledgeWriteError(r.status, detail || `${r.status} ${r.statusText}`.trim());
}

export async function rememberToKb(kb: string, body: IngestWire): Promise<{ id: string; path: string }> {
  const r = await fetch(`${currentDaemonBase()}/api/kb/${encodeURIComponent(kb)}/artifacts`, {
    method: "POST",
    headers: { Accept: "application/json", "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!r.ok) throw await failure(r);
  return (await r.json()) as { id: string; path: string };
}

// ---- flag ------------------------------------------------------------------

/** The id of an open `[kb-flag]` comment on the memory, or null. Throws on a failed read. */
export async function findOpenFlag(kb: string, id: string): Promise<string | null> {
  const qs = new URLSearchParams({ status: "open", artifact_id: id });
  const r = await fetch(`${currentDaemonBase()}/api/kb/${encodeURIComponent(kb)}/reviews?${qs.toString()}`, {
    headers: { Accept: "application/json" },
  });
  if (!r.ok) throw await failure(r);
  const j = (await r.json()) as { comments?: Array<{ comment_id?: string; body?: string }> } | null;
  const hit = (j?.comments ?? []).find((c) => typeof c.body === "string" && c.body.startsWith(FLAG_PREFIX));
  return hit?.comment_id ?? null;
}

/** File one `[kb-flag]` comment; an existing open flag means nothing is written. */
export async function flagMemory(kb: string, id: string, reason: string): Promise<void> {
  const text = reason.trim();
  if (text === "") throw new KnowledgeWriteError(400, "A reason is required");
  const open = await findOpenFlag(kb, id);
  if (open !== null) throw new KnowledgeWriteError(409, "Already flagged", "already-flagged");
  try {
    await addComment(kb, id, { body: `${FLAG_PREFIX}${text}`, anchor: { kind: "file" }, author: "you" });
  } catch (e) {
    if (e instanceof ApiError) throw new KnowledgeWriteError(e.status, e.problem?.detail || e.problem?.title || e.message);
    throw e;
  }
}
