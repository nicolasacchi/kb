import type { DocSummary, FolderNode } from "../api/client";

// The Library's opening list: the newest documents, one box per folder. Pure. The rows come in newest first and keep
// that order; a box stands where its newest document stands.

/** The rows of a box before its "All N in this folder". */
export const GROUP_ROWS = 3;
/**
 * How folders are cut is decided on the first page of rows only: reading further back adds rows to the boxes that are
 * there and new boxes under them, and never cuts one in two under the reader's eyes.
 */
export const GROUP_SAMPLE = 200;

export type DocGroup = {
  /** The folder's path, "" for the documents that are in none. */
  folder: string;
  /** Only the documents directly in it: its subfolders have boxes of their own. */
  exact: boolean;
  docs: DocSummary[];
};

const partsOf = (d: DocSummary): string[] => (d.folder ?? "").split("/").filter(Boolean);

/** The folders that are opened up one level: each holds more than half of the documents, and has folders inside. */
function foldersToSplit(sample: readonly DocSummary[]): Set<string> {
  const out = new Set<string>();
  const walk = (docs: readonly DocSummary[], depth: number) => {
    const inside = new Map<string, DocSummary[]>();
    for (const d of docs) {
      const parts = partsOf(d);
      if (parts.length <= depth) continue;
      const key = parts.slice(0, depth + 1).join("/");
      inside.set(key, [...(inside.get(key) ?? []), d]);
    }
    for (const [folder, rows] of inside) {
      if (rows.length <= GROUP_ROWS || rows.length * 2 <= sample.length) continue;
      if (rows.every((d) => partsOf(d).length === depth + 1)) continue;
      out.add(folder);
      walk(rows, depth + 1);
    }
  };
  walk(sample, 0);
  return out;
}

/** The boxes, or null when everything is in one place: then a plain list says more than a box with three rows. */
export function groupDocs(docs: readonly DocSummary[]): DocGroup[] | null {
  const split = foldersToSplit(docs.slice(0, GROUP_SAMPLE));
  const groups = new Map<string, DocGroup>();
  for (const d of docs) {
    const parts = partsOf(d);
    let depth = Math.min(1, parts.length);
    while (depth > 0 && depth < parts.length && split.has(parts.slice(0, depth).join("/"))) depth += 1;
    const folder = parts.slice(0, depth).join("/");
    const group = groups.get(folder);
    if (group) group.docs.push(d);
    else groups.set(folder, { folder, exact: split.has(folder), docs: [d] });
  }
  return groups.size > 1 ? [...groups.values()] : null;
}

export function findFolder(nodes: readonly FolderNode[], path: string): FolderNode | null {
  for (const n of nodes) {
    if (n.path === path) return n;
    if (path.startsWith(`${n.path}/`)) return findFolder(n.children, path);
  }
  return null;
}

/** How many documents a box stands for, or null when that is not known (rows are still on the server). */
export function groupTotal(group: DocGroup, folders: readonly FolderNode[], hasMore: boolean): number | null {
  if (!hasMore) return group.docs.length;
  const node = group.folder ? findFolder(folders, group.folder) : null;
  if (!node) return null;
  const below = group.exact ? node.children.reduce((n, c) => n + c.count, 0) : 0;
  return Math.max(node.count - below, group.docs.length);
}

/** Every folder of the tree, counted. */
export function countFolders(nodes: readonly FolderNode[]): number {
  return nodes.reduce((n, f) => n + 1 + countFolders(f.children), 0);
}

/** "docs/research" as it is read: "docs / research". */
export const folderWords = (path: string): string => path.split("/").filter(Boolean).join(" / ");
