// The files that were uploaded, pasted, dropped or sent into a terminal, read from the listing of its `up/` folder:
// it knows them after a reload too, and it is the same for every program. Pure.
//
// The runner stores a file as `<first 12 hex digits of its sha256>-<name>`.

import type { FsEntry } from "../../api/generated/FsEntry";

const STORED = /^([0-9a-f]{12})-/;

/** Every name the runner gives; a picture sent the old way is `<sha256>.<ext>`. */
const GIVEN = /^(?:[0-9a-f]{12}-|[0-9a-f]{64}\.)[A-Za-z0-9._-]+$/;

/** Whether this file was sent into the terminal: a program can write into that folder too. */
export const wasSent = (name: string): boolean => GIVEN.test(name);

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

/** The start of the sha256 of its contents; null for a name the runner did not give this way. */
export const shaOf = (stored: string): string | null => STORED.exec(stored)?.[1] ?? (/^[0-9a-f]{64}\./.test(stored) ? stored.slice(0, 12) : null);
