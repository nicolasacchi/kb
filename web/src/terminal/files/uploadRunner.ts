// FXUI — the imperative half of the upload queue: a module-level store per
// terminal (so a rail-tab switch does not drop an upload in flight) that runs
// `uploadQueue.ts` one file at a time through `filesApi.uploadFile`. On success
// the file lands in Recent and the `up` listing is invalidated; on failure the
// row AND a toast say why. A cancel aborts the request of the in-flight file.

import type { QueryClient } from "@tanstack/react-query";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { useSyncExternalStore } from "react";
import { toast } from "../../lib/toast";
import { displayName } from "./displayName";
import { DriveError } from "../phone/driveApi";
import { fileRefusal, uploadFile, uploadMessage, type UploadTransport } from "./filesApi";
import { invalidateNow } from "../../api/eventRefresh";
import { dropJustAttached, noteAttached, resetJustAttached } from "./justAttachedStore";
import { KEPT_KEY } from "./keptApi";
import { addRecent, dropRecent } from "./recentStore";
import * as Q from "./uploadQueue";

/** What became of the files of one `enqueueFiles` call. */
export interface BatchResult {
  /** The files that are stored, in the order they were given. */
  done: FileUploadAnswer[];
  /** Refused here or by the server. A cancelled file is neither. */
  failed: number;
}

/** One call that waits for its files. It holds the results itself: "Clear finished" may drop the rows before the end. */
interface Batch {
  order: readonly number[];
  left: Set<number>;
  done: Map<number, FileUploadAnswer>;
  failed: number;
  resolve: (r: BatchResult) => void;
}

interface Entry {
  state: Q.QueueState;
  abort: Map<number, AbortController>;
  running: boolean;
  batches: Batch[];
}

const entries = new Map<string, Entry>();
const listeners = new Set<() => void>();
let snap = new Map<string, Q.QueueState>();
let transportOverride: UploadTransport | undefined;

const entry = (t: string): Entry => {
  let e = entries.get(t);
  if (!e) {
    e = { state: Q.emptyQueue, abort: new Map(), running: false, batches: [] };
    entries.set(t, e);
  }
  return e;
};

function set(t: string, state: Q.QueueState): void {
  entry(t).state = state;
  snap = new Map(snap).set(t, state);
  for (const l of listeners) l();
}

/** File `id` is through: stored, failed or cancelled. Only the first word on it counts (a cancelled one can land late). */
function settle(e: Entry, id: number, how: FileUploadAnswer | "failed" | "cancelled"): void {
  const b = e.batches.find((x) => x.left.has(id));
  if (b === undefined) return;
  b.left.delete(id);
  if (how === "failed") b.failed += 1;
  else if (how !== "cancelled") b.done.set(id, how);
  if (b.left.size > 0) return;
  e.batches = e.batches.filter((x) => x !== b);
  b.resolve({ done: b.order.flatMap((i) => b.done.get(i) ?? []), failed: b.failed });
}

/** Test seam: swap the transport for every upload. */
export function setUploadTransport(t: UploadTransport | undefined): void {
  transportOverride = t;
}

/** The transport override in force (a test seam), or undefined for the real one. */
export function currentUploadTransport(): UploadTransport | undefined {
  return transportOverride;
}

export function resetUploads(): void {
  for (const e of entries.values()) for (const a of e.abort.values()) a.abort();
  for (const e of entries.values()) for (const b of e.batches) b.resolve({ done: [], failed: 0 });
  entries.clear();
  resetJustAttached();
  snap = new Map();
  for (const l of listeners) l();
}

async function pump(termId: string, qc: QueryClient | undefined): Promise<void> {
  const e = entry(termId);
  if (e.running) return;
  e.running = true;
  try {
    for (;;) {
      const item = Q.nextToSend(e.state);
      if (!item) return;
      const ac = new AbortController();
      e.abort.set(item.id, ac);
      set(termId, Q.start(e.state, item.id));
      try {
        const res = await uploadFile(termId, item.file, {
          index: item.index,
          signal: ac.signal,
          transport: transportOverride,
          onProgress: (loaded, total) => set(termId, Q.progress(entry(termId).state, item.id, loaded, total)),
        });
        // A Cancel that lost the race: the file is stored, so the row says so (late)
        // and Recent lists it once. A real abort lands in the catch below instead.
        const wasCancelled = entry(termId).state.items.find((i) => i.id === item.id)?.status === "cancelled";
        set(termId, wasCancelled ? Q.landed(entry(termId).state, item.id, res) : Q.succeed(entry(termId).state, item.id, res));
        addRecent(termId, res);
        if (qc !== undefined) {
          invalidateNow(qc, { queryKey: ["term", "files", termId, "up"] });
          if (res.kb.status === "stored") invalidateNow(qc, { queryKey: KEPT_KEY });
        }
        settle(e, item.id, res);
      } catch (err) {
        const cur = entry(termId).state.items.find((i) => i.id === item.id);
        if (cur?.status === "cancelled" || (err instanceof DOMException && err.name === "AbortError")) {
          set(termId, Q.cancel(entry(termId).state, item.id));
          settle(e, item.id, "cancelled");
        } else {
          const msg = uploadMessage(err);
          set(termId, Q.fail(entry(termId).state, item.id, msg, err instanceof DriveError ? err.status : null));
          toast.err(`${displayName(item.file.name)}: ${msg}`);
          settle(e, item.id, "failed");
        }
      } finally {
        e.abort.delete(item.id);
      }
    }
  } finally {
    e.running = false;
  }
}

/**
 * Queue files for upload (oversize and empty ones are refused here with a toast, no request). Resolves once each of
 * them is stored, failed or cancelled; a call made meanwhile waits behind this one.
 */
export function enqueueFiles(
  termId: string,
  files: readonly File[],
  index: boolean,
  qc?: QueryClient,
): Promise<BatchResult> {
  const ok: File[] = [];
  for (const f of files) {
    const refusal = fileRefusal(f);
    if (refusal !== null) toast.err(`${displayName(f.name)}: ${refusal}`);
    else ok.push(f);
  }
  const failed = files.length - ok.length;
  if (ok.length === 0) return Promise.resolve({ done: [], failed });
  const e = entry(termId);
  const first = e.state.nextId;
  set(termId, Q.enqueue(e.state, ok, index));
  return follow(termId, ok.map((_, i) => first + i), failed, qc);
}

/** Wait for the files `order` of the queue, and see that it runs. */
function follow(termId: string, order: readonly number[], failed: number, qc: QueryClient | undefined): Promise<BatchResult> {
  const all = new Promise<BatchResult>((resolve) => {
    entry(termId).batches.push({ order, left: new Set(order), done: new Map(), failed, resolve });
  });
  // Once all of them are through, so that the picture shown does not change under the reader.
  void all.then(({ done }) => noteAttached(termId, done));
  void pump(termId, qc);
  return all;
}

/** Send files of the list once more, each from the row it has. */
export function retryUploads(termId: string, ids: readonly number[], qc?: QueryClient): Promise<BatchResult> {
  const e = entry(termId);
  // One whose request is still ending has its last word to say first.
  const again = e.state.items.filter((i) => ids.includes(i.id) && Q.canRetry(i) && !e.abort.has(i.id)).map((i) => i.id);
  if (again.length === 0) return Promise.resolve({ done: [], failed: 0 });
  set(termId, again.reduce(Q.retry, e.state));
  return follow(termId, again, 0, qc);
}

/** `name` came into the terminal by another way than the queue: it has its row at the top like one that was sent. */
export function noteSent(termId: string, name: string, answer: FileUploadAnswer): void {
  set(termId, Q.addDone(entry(termId).state, new File([], name), answer));
  addRecent(termId, answer);
}

export function cancelUpload(termId: string, id: number): void {
  const e = entry(termId);
  set(termId, Q.cancel(e.state, id));
  settle(e, id, "cancelled");
  e.abort.get(id)?.abort();
}

/** Cancel the upload that runs and every one that waits. */
export function cancelUploads(termId: string): void {
  const open = entry(termId).state.items.filter((i) => i.status === "queued" || i.status === "uploading");
  // Those that wait first: the one that runs makes room for the next as it ends.
  for (const i of [...open].reverse()) cancelUpload(termId, i.id);
}

/** Take the row of a file that was not uploaded off the list. */
export function removeUpload(termId: string, id: number): void {
  set(termId, Q.remove(entry(termId).state, id));
}

/** The file is gone from the terminal: nothing here says any more that it is there. */
export function dropUploaded(termId: string, stored: string): void {
  const { state } = entry(termId);
  const items = state.items.filter((i) => i.status !== "done" || i.result?.name !== stored);
  if (items.length !== state.items.length) set(termId, { ...state, items });
  dropRecent(termId, stored);
  dropJustAttached(termId, stored);
}

const subscribe = (l: () => void): (() => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

export function useUploadQueue(termId: string): Q.QueueState {
  return useSyncExternalStore(
    subscribe,
    () => snap.get(termId) ?? Q.emptyQueue,
    () => Q.emptyQueue,
  );
}
