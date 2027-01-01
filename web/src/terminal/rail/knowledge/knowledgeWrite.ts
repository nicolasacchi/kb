// KNOWACT — saving a memory from the Knowledge tab, a new one or one that takes
// the place of another, through `POST /api/kb/{kb}/artifacts` (what `kb remember`
// calls). No React here; every function is pure or a single fetch. The target
// ladder mirrors the CLI's `pick_memory_target`.

import { currentDaemonBase } from "../../../api/base";
import { deriveMemoryTitle } from "../../../api/client";
import type { KbSummary } from "../../../api/generated/KbSummary";

export const SUMMARY_MAX = 200;
/** What is kept with "Wrong or old", as the server takes it. */
export const NOTE_MAX = 280;

export class KnowledgeWriteError extends Error {
  readonly status: number;
  constructor(status: number, detail: string) {
    super(detail);
    this.name = "KnowledgeWriteError";
    this.status = status;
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

// ---- target ladder ---------------------------------------------------------

export interface RememberTarget {
  kind: "ok";
  kb: string;
  scope: "project" | "global";
  linked_kbs: string[];
  /** Only for a plain global target: the project, whose name the memory gets as its tag. */
  project?: string;
  /** Who will get it, for the form. */
  caption: string;
}
export type RememberTargetResult = RememberTarget | { kind: "none"; reason: string };

/** The corpus of a project: one that names it in `project_slugs`, else `memory-<slug>`. */
export function projectCorpus(kbs: readonly KbSummary[], slug: string): string | undefined {
  const own = kbs.filter((k) => k.memory_scope === "project");
  return (own.find((k) => (k.project_slugs ?? []).includes(slug)) ?? own.find((k) => k.name === `memory-${slug}`))?.name;
}

/**
 * Where a new memory lands. (a) the project's own corpus wins (`projectCorpus`); (b) else the single global corpus (the
 * one called `memory` when several exist, as the CLI prefers it), linked to a
 * kb named exactly `<slug>` when one exists, else plain global; (c) none.
 */
export function resolveRememberTarget(kbs: readonly KbSummary[], slug: string | undefined): RememberTargetResult {
  if (!slug) return { kind: "none", reason: "The project is not known yet" };
  const project = projectCorpus(kbs, slug);
  if (project !== undefined) {
    return { kind: "ok", kb: project, scope: "project", linked_kbs: [], caption: `For ${slug}.` };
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
    return { kind: "ok", kb, scope: "global", linked_kbs: [slug], caption: `For ${slug}.` };
  }
  return { kind: "ok", kb, scope: "global", linked_kbs: [], project: slug, caption: `For ${slug}. Others get it only when a question names ${slug}.` };
}

// ---- remember --------------------------------------------------------------

export interface IngestWire {
  title: string;
  body: string;
  summary: string;
  session_id?: string;
  global?: boolean;
  linked_kbs?: string[];
  tags?: string[];
  supersedes?: string;
  author: "you";
}

/**
 * The ONE place the wire's `(global, linked_kbs)` comes from, so the caption the
 * operator reads and the body that is sent cannot disagree. Parity with the CLI's
 * `resolve_visibility` (kb-cli memory.rs): with nothing linked the wire says
 * `global: true`, INCLUDING for a `memory-<slug>` project corpus (the CLI's
 * `resolve_memory_kb` returns no auto-link there, so it falls to the default
 * `(true, [])`; the corpus itself, not the flag, scopes such a memory). A target
 * linked to the project kb is `(false, [kb])`.
 */
export function visibilityFor(target: Pick<RememberTarget, "scope" | "linked_kbs">): { global: boolean; linked_kbs: string[] } {
  const linked = [...target.linked_kbs];
  return { global: linked.length === 0, linked_kbs: linked };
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

/**
 * A memory that takes the place of `old`. Who gets it, its tags, its pin and its importance are not named: the server
 * takes them from the old one. Its title is made from the new text.
 */
export function correctBody(input: { text: string; summary: string; sid?: string; old: string }): IngestWire {
  const text = input.text.trim();
  return { title: deriveMemoryTitle(text), body: text, summary: input.summary.trim(), supersedes: input.old, author: "you", ...(input.sid ? { session_id: input.sid } : {}) };
}

/** The server's words for a refusal. */
export async function failure(r: Response): Promise<KnowledgeWriteError> {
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
