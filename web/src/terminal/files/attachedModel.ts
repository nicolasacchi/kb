// The files that were uploaded, pasted, dropped or sent into a terminal, read from the listing of its `up/` folder:
// it knows them after a reload too, and it is the same for every program. Pure.
//
// The runner stores a file as `<first 12 hex digits of its sha256>-<name>`.

import type { FsEntry } from "../../api/generated/FsEntry";
import type { KeptFile } from "../../api/generated/KeptFile";

const STORED = /^([0-9a-f]{12})-/;

/** The name without the runner's prefix. */
export function shortName(name: string): string {
  const short = name.replace(STORED, "");
  return short === "" ? name : short;
}

/** Regular files, the newest first. A hidden one is an upload that is not finished. */
export function attachedFiles(entries: readonly FsEntry[] | undefined): FsEntry[] {
  return (entries ?? [])
    .filter((e) => e.kind === "file" && !e.hidden && !e.name.startsWith("."))
    .sort((a, b) => b.mtime_unix - a.mtime_unix || (a.name < b.name ? -1 : 1));
}

/**
 * What the kept list leaves out while the attached files are shown: the ones of this terminal that are among them, by
 * their contents. "wait": the listing is on its way, so every file of this terminal is expected there.
 */
export function withoutAttached(kept: readonly KeptFile[], termId: string, attached: readonly FsEntry[] | "wait"): KeptFile[] {
  if (attached === "wait") return kept.filter((f) => f.term_id !== termId);
  const there = new Set(attached.flatMap((e) => STORED.exec(e.name)?.[1] ?? []));
  return kept.filter((f) => f.term_id !== termId || !there.has(f.sha256.slice(0, 12)));
}
