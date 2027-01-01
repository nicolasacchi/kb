// The list "You sent" of the Files tab: one row for each file he gave this terminal, joined from three places. The
// upload queue of this page knows what is on its way and what went wrong; the listing of the terminal's `up/` folder
// knows what is there, after a reload too; the kept list of kb knows it when the terminal has ended. Pure.
//
// A file is known by the first 12 hex digits of its sha256, which its stored name begins with. A row that began in
// the queue keeps its key, so it stays the same row, at the same place, while it goes from waiting to sent.

import type { FsEntry } from "../../api/generated/FsEntry";
import type { KeptFile } from "../../api/generated/KeptFile";
import { attachedFiles, shaOf, shortName } from "./attachedModel";
import { notKept } from "./keepApi";
import { fullySent, type QueueItem } from "./uploadQueue";

export type SentState = "waiting" | "sending" | "sent" | "failed" | "cancelled";

export interface SentRow {
  readonly key: string;
  /** As he named it. */
  readonly name: string;
  readonly state: SentState;
  readonly bytes: number;
  /** Unix seconds; 0 when not known: it was sent a moment ago. */
  readonly at: number;
  /** How much of it went, while it is sent. */
  readonly pct: number;
  /** What went wrong, or why kb has no copy. */
  readonly why: string | null;
  /** He pressed Cancel, and it was there already. */
  readonly late: boolean;
  /** Its name in the terminal's upload folder. */
  readonly stored: string | null;
  readonly item: QueueItem | null;
  readonly kept: KeptFile | null;
}

export interface SentSources {
  readonly queue: readonly QueueItem[];
  /** The terminal's upload folder; null when it cannot be read. */
  readonly folder: readonly FsEntry[] | null;
  /** The files kb keeps of this terminal. Read only when it has ended. */
  readonly kept: readonly KeptFile[];
}

const STATE: Readonly<Record<QueueItem["status"], SentState>> = { queued: "waiting", uploading: "sending", done: "sent", error: "failed", cancelled: "cancelled" };

function rowOfItem(item: QueueItem, listed: ReadonlyMap<string, FsEntry>, copies: ReadonlyMap<string, KeptFile>): SentRow {
  const stored = item.result?.name ?? null;
  const e = stored === null ? undefined : listed.get(stored);
  let why = item.result === null ? null : notKept(item.result.kb);
  if (item.status === "error") why = item.error ?? "the upload failed";
  else if (item.status === "cancelled" && fullySent(item)) why = "It may be there already.";
  return {
    key: `q:${item.id}`,
    name: item.file.name === "" ? "file" : item.file.name,
    state: STATE[item.status],
    bytes: item.result?.bytes ?? item.file.size,
    at: e?.mtime_unix ?? 0,
    pct: item.total > 0 ? Math.min(100, Math.round((item.loaded / item.total) * 100)) : 0,
    why,
    late: item.late,
    stored,
    item,
    // A terminal that ended while this page was open: what was sent is read from kb's copy now.
    kept: copies.get((stored === null ? null : shaOf(stored)) ?? "") ?? null,
  };
}

const plain = { state: "sent", pct: 100, why: null, late: false, item: null } as const;

export function sentRows({ queue, folder, kept }: SentSources): SentRow[] {
  const files = attachedFiles(folder ?? []);
  const listed = new Map(files.map((e) => [e.name, e]));
  const copies = new Map([...kept].reverse().map((f) => [f.sha256.slice(0, 12), f]));
  const out: SentRow[] = [];
  /** By contents: the same bytes sent twice are one row, the newest. */
  const there = new Set<string>();
  const add = (row: SentRow, sha: string | null): void => {
    if (sha !== null && there.has(sha)) return;
    if (sha !== null) there.add(sha);
    out.push(row);
  };
  // The newest on top, also while it is sent.
  for (const item of [...queue].reverse()) add(rowOfItem(item, listed, copies), item.result === null ? null : shaOf(item.result.name));
  for (const e of files) add({ ...plain, key: `up:${e.name}`, name: shortName(e.name), bytes: e.bytes, at: e.mtime_unix, stored: e.name, kept: null }, shaOf(e.name));
  for (const f of kept) add({ ...plain, key: `kb:${f.id}`, name: f.name, bytes: f.size, at: f.kept_at, stored: null, kept: f }, f.sha256.slice(0, 12));
  return out;
}

export interface Batch {
  readonly total: number;
  /** How many are through, whatever became of them. */
  readonly through: number;
  readonly sent: number;
  readonly failed: readonly QueueItem[];
}

/** Which files of the queue the line for many speaks of. `going`: some of them are on their way. */
export interface Span {
  readonly ids: readonly number[];
  readonly going: boolean;
}

/**
 * It begins once more than one is on its way, and stays until the next many: one more file after it is not of it. Those
 * of it that are sent once more are. The same `Span` comes back while nothing of it changed.
 */
export function batchSpan(queue: readonly QueueItem[], was: Span | null): Span | null {
  const open = queue.filter((i) => i.status === "queued" || i.status === "uploading").map((i) => i.id);
  if (was === null || !was.going) {
    if (was !== null && open.length > 0 && open.every((id) => was.ids.includes(id))) return { ids: was.ids, going: true };
    return open.length > 1 ? { ids: open, going: true } : was;
  }
  // What was added meanwhile goes with it.
  const more = open.filter((id) => !was.ids.includes(id));
  if (more.length > 0) return { ids: [...was.ids, ...more], going: true };
  return open.length > 0 ? was : { ids: was.ids, going: false };
}

export function batchOf(queue: readonly QueueItem[], span: Span | null): Batch | null {
  if (span === null) return null;
  const batch = queue.filter((i) => span.ids.includes(i.id));
  const through = batch.filter((i) => i.status !== "queued" && i.status !== "uploading").length;
  return batch.length === 0 ? null : { total: batch.length, through, sent: batch.filter((i) => i.status === "done").length, failed: batch.filter((i) => i.status === "error") };
}
