// CONVREADER: the pure resolver behind a Conversation-view file or commit chip that opens the
// kb-code reader. The ONLY source of a repo name is the operator-declared `[kb.*] code_repos`
// table (absolute repo root -> kb-code repo name): a repo is never guessed from a path, a cwd, a
// basename or a project slug. The map is a declared claim, not a trust class; kb-code validates
// the path itself when the reader opens. No React, no network.

import type { CommitOut } from "../../api/generated/CommitOut";
import type { CodeReaderResolver } from "./convLinks";

/** The commit fields the resolver reads (a subset of the wire row, so tests stay small). */
export type CommitRoot = Pick<CommitOut, "sha" | "sha_full" | "repo_root">;

export const MISS_NOT_ABSOLUTE = "This path is not absolute, so no code_repos root can claim it";
export const MISS_NOT_NORMAL = "This path has an empty, . or .. segment, so no code_repos root claims it";
export const MISS_COMMIT_NO_ROOT = "This commit has no recorded repo root, so no code_repos root can claim it";
export const MISS_NO_ROOT = "No code_repos root contains this path (a worktree root must be declared too)";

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
  codeRepos: Readonly<Record<string, string | undefined>> | undefined;
  commits?: readonly CommitRoot[];
}

/** The resolver, or undefined when the table has no usable entry (nothing could ever resolve). */
export function buildCodeReader({ codeUrl, codeRepos, commits }: BuildCodeReaderInput): CodeReaderResolver | undefined {
  // Longest root first, so the first prefix hit is the longest one.
  const roots: [string, string][] = [];
  for (const [root, repo] of Object.entries(codeRepos ?? {})) {
    if (repo && usableRoot(root)) roots.push([root, repo]);
  }
  roots.sort((a, b) => b[0].length - a[0].length);
  if (roots.length === 0) return undefined;
  const byRoot = new Map(roots);
  const rootOf = new Map<string, string>();
  const noRoot = new Set<string>();
  for (const c of commits ?? []) {
    // An empty sha_full is as good as absent: fall back to the abbreviated sha.
    const sha = (c.sha_full || c.sha)?.toLowerCase();
    if (!sha) continue;
    if (c.repo_root) rootOf.set(sha, trimSlashes(c.repo_root));
    else noRoot.add(sha);
  }
  return {
    codeUrl,
    repoFor(path) {
      if (structuralMiss(path)) return null;
      for (const [root, repo] of roots) {
        if (path.startsWith(`${root}/`)) {
          const rel = path.slice(root.length + 1);
          return rel ? { repo, rel } : null;
        }
      }
      return null;
    },
    missReason(path) {
      return structuralMiss(path) ?? MISS_NO_ROOT;
    },
    commitRepo(fullSha) {
      const root = rootOf.get(fullSha.toLowerCase());
      return root !== undefined ? (byRoot.get(root) ?? null) : null;
    },
    commitMissReason(fullSha) {
      const sha = fullSha.toLowerCase();
      return rootOf.has(sha) ? undefined : noRoot.has(sha) ? MISS_COMMIT_NO_ROOT : undefined;
    },
  };
}
