// CONVREADER: the pure resolver behind a Conversation-view file or commit chip that opens the
// kb-code reader. The ONLY source of a repo name is the operator-declared `[kb.*] code_repos`
// table (absolute repo root -> kb-code repo name): a repo is never guessed from a path, a cwd, a
// basename or a project slug. The map is a declared claim, not a trust class; kb-code validates
// the path itself when the reader opens. No React, no network.
//
// A copy (git worktree) is not declared: what git lists as a copy of a declared main folder is read under that
// folder's name (`CopyRoot`, from useCopyRoots.ts). kb-code does not see the copy itself, only its branch, so a file
// opens as that branch has it, and only when git says that nothing of it is uncommitted.

import type { CommitOut } from "../../api/generated/CommitOut";
import { httpCodeUrl } from "../../lib/codeDoors";
import type { CodeReaderResolver } from "./convLinks";

/** The commit fields the resolver reads (a subset of the wire row, so tests stay small). */
export type CommitRoot = Pick<CommitOut, "sha" | "sha_full" | "repo_root">;

export const MISS_NOT_ABSOLUTE = "This path is not absolute, so no code_repos root can claim it";
export const MISS_NOT_NORMAL = "This path has an empty, . or .. segment, so no code_repos root claims it";
export const MISS_COMMIT_NO_ROOT = "This commit has no recorded repo root, so no code_repos root can claim it";
export const MISS_NO_ROOT = "No code_repos root contains this path, or the main folder of its copy";
export const MISS_NO_BRANCH = "This copy is on no branch, so the code reader has no text of it";
export const MISS_NOT_COMMITTED = "This file is not committed yet, so the code reader does not have it as it is now";
export const MISS_COMMITTED_UNKNOWN = "Whether this file is committed is not known now";

/** A copy of a repository. */
export interface CopyRoot {
  folder: string;
  /** The main folder of its repository. */
  main: string;
  /** Null: on none. */
  branch: string | null;
  /** The files that are not committed, from `folder`; a folder of new files ends in `/`. Undefined: not known. */
  uncommitted: readonly string[] | undefined;
}

type Table = Readonly<Record<string, string | undefined>>;

/**
 * The kb-code repo of the first of `folders` that a corpus declares, with that corpus's kb-code. For a place that
 * belongs to no corpus: null when none declares it, and when two name different ones.
 */
export function declaredRepo(
  kbs: readonly { code_url: string | null; code_repos?: Table }[] | undefined,
  folders: readonly (string | undefined)[],
): { codeUrl: string; repo: string } | null {
  for (const folder of folders) {
    if (folder === undefined || !usableRoot(folder)) continue;
    const found = new Map<string, { codeUrl: string; repo: string }>();
    for (const kb of kbs ?? []) {
      const repo = kb.code_repos?.[folder];
      const codeUrl = httpCodeUrl(kb.code_url)?.replace(/\/+$/, "");
      if (repo && codeUrl) found.set(`${codeUrl} ${repo}`, { codeUrl, repo });
    }
    if (found.size > 0) return found.size === 1 ? [...found.values()][0]! : null;
  }
  return null;
}

/** A declared root is usable only when it is an absolute, normalised, non-root path. */
function usableRoot(root: string): boolean {
  if (!root.startsWith("/") || root === "/" || root.endsWith("/")) return false;
  return !root.split("/").slice(1).some((s) => s === "" || s === "." || s === "..");
}

const trimSlashes = (p: string): string => p.replace(/\/+$/, "");

/** Why `path` can never be claimed by a root, or null when only the table can decide. */
function structuralMiss(path: string): string | null {
  if (!path.startsWith("/")) return MISS_NOT_ABSOLUTE;
  if (path.split("/").slice(1).some((s) => s === "" || s === "." || s === "..")) return MISS_NOT_NORMAL;
  return null;
}

export interface BuildCodeReaderInput {
  /** A validated kb-code base URL (the caller has already run it through `validCodeUrl`). */
  codeUrl: string;
  codeRepos: Table | undefined;
  commits?: readonly CommitRoot[];
  copies?: readonly CopyRoot[];
}

/** The resolver, or undefined when the table has no usable entry (nothing could ever resolve). */
export function buildCodeReader({ codeUrl, codeRepos, commits, copies }: BuildCodeReaderInput): CodeReaderResolver | undefined {
  // Longest root first, so the first prefix hit is the longest one.
  const roots: [string, string][] = [];
  for (const [root, repo] of Object.entries(codeRepos ?? {})) {
    if (repo && usableRoot(root)) roots.push([root, repo]);
  }
  roots.sort((a, b) => b[0].length - a[0].length);
  if (roots.length === 0) return undefined;
  const byRoot = new Map(roots);
  // A copy that is declared itself is a root like any other.
  const undeclared = (copies ?? []).filter((c) => !byRoot.has(c.folder)).sort((a, b) => b.folder.length - a.folder.length);
  const rootOf = new Map<string, string>();
  const noRoot = new Set<string>();
  for (const c of commits ?? []) {
    // An empty sha_full is as good as absent: fall back to the abbreviated sha.
    const sha = (c.sha_full || c.sha)?.toLowerCase();
    if (!sha) continue;
    if (c.repo_root) rootOf.set(sha, trimSlashes(c.repo_root));
    else noRoot.add(sha);
  }
  type Hit = NonNullable<ReturnType<CodeReaderResolver["repoFor"]>>;
  const look = (path: string): Hit | string => {
    const miss = structuralMiss(path);
    if (miss) return miss;
    const root = roots.find(([r]) => path.startsWith(`${r}/`));
    // A copy can lie inside its main folder: the nearest folder is the one the file is of.
    const copy = undeclared.find((c) => path.startsWith(`${c.folder}/`) && c.folder.length > (root?.[0].length ?? 0));
    const rel = path.slice((copy?.folder ?? root?.[0] ?? path).length + 1);
    const repo = copy === undefined ? root?.[1] : byRoot.get(copy.main);
    if (!repo || !rel) return MISS_NO_ROOT;
    if (copy === undefined) return { repo, rel };
    if (copy.branch === null) return MISS_NO_BRANCH;
    if (copy.uncommitted === undefined) return MISS_COMMITTED_UNKNOWN;
    if (copy.uncommitted.some((f) => f === rel || (f.endsWith("/") && rel.startsWith(f)))) return MISS_NOT_COMMITTED;
    return { repo, rel, ref: copy.branch };
  };
  return {
    codeUrl,
    repoFor(path) {
      const at = look(path);
      return typeof at === "string" ? null : at;
    },
    missReason(path) {
      const at = look(path);
      return typeof at === "string" ? at : undefined;
    },
    commitRepo(fullSha) {
      const root = rootOf.get(fullSha.toLowerCase());
      if (root === undefined) return null;
      // A commit is the same one in every copy.
      const main = undeclared.find((c) => c.folder === root)?.main;
      return byRoot.get(root) ?? (main === undefined ? null : (byRoot.get(main) ?? null));
    },
    commitMissReason(fullSha) {
      const sha = fullSha.toLowerCase();
      return rootOf.has(sha) ? undefined : noRoot.has(sha) ? MISS_COMMIT_NO_ROOT : undefined;
    },
  };
}
