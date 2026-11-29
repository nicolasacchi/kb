// SHAREFILES — the pure model behind /send-file: one row per picked file,
// derived from the files and the upload-queue items the runner holds for the
// destination terminal. No I/O, no React.

import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { FILE_CAP_MESSAGE, fileRefusal } from "../files/filesApi";
import type { QueueItem } from "../files/uploadQueue";

/** The transport's own line for a dropped connection (see `xhrTransport`). */
export const NETWORK_MESSAGE = "Network error while uploading.";
/** `uploadMessage`'s lines for the two retryable server refusals. */
const QUOTA_MESSAGE = "Upload area is full (128 MiB per session).";
const RUNNER_MESSAGE = "The terminal's runner is not reachable. Try again in a moment.";
const GENERIC_MESSAGE = "Could not upload the file.";

export type RowStatus =
  | "ready" // picked, nothing sent yet
  | "queued"
  | "uploading"
  | "done"
  | "error" // retryable (network, quota, runner, unknown)
  | "refused" // the server (or an empty file) said no with a typed reason: retrying cannot help
  | "too-large";

export interface SendRow {
  key: string;
  file: File;
  status: RowStatus;
  message: string | null;
  result: FileUploadAnswer | null;
}

/** A bare "415 Unsupported Media Type" status line is not a typed reason: treat it as retryable. */
const BARE_STATUS = /^\d{3}\b/;

/** Sort a failed upload's message into retryable `error`, `too-large` or `refused`. */
export function classifyFailure(message: string | null, httpStatus: number | null = null): { status: RowStatus; message: string } {
  const m = message ?? GENERIC_MESSAGE;
  if (m === FILE_CAP_MESSAGE) return { status: "too-large", message: m };
  if (httpStatus !== null) {
    // The status is authoritative: transport (0), 5xx, 408 and 429 may clear on a retry;
    // any other 4xx is a typed refusal a retry cannot change (413 quota is the one retryable 4xx here).
    const transient = httpStatus === 0 || httpStatus >= 500 || httpStatus === 408 || httpStatus === 429 || m === QUOTA_MESSAGE;
    return { status: transient || httpStatus < 400 ? "error" : "refused", message: m };
  }
  if (m === NETWORK_MESSAGE || m === QUOTA_MESSAGE || m === RUNNER_MESSAGE || m === GENERIC_MESSAGE || BARE_STATUS.test(m)) {
    return { status: "error", message: m };
  }
  return { status: "refused", message: m };
}

/** The newest queue item for exactly this `File` object, or undefined. */
function itemFor(file: File, items: readonly QueueItem[]): QueueItem | undefined {
  for (let i = items.length - 1; i >= 0; i -= 1) if (items[i].file === file) return items[i];
  return undefined;
}

export function buildRows(files: readonly File[], items: readonly QueueItem[]): SendRow[] {
  return files.map((file, n) => {
    const key = `${n}-${file.name}`;
    const item = itemFor(file, items);
    if (item === undefined) {
      const refusal = fileRefusal(file);
      if (refusal === null) return { key, file, status: "ready", message: null, result: null };
      if (refusal === FILE_CAP_MESSAGE) return { key, file, status: "too-large", message: refusal, result: null };
      return { key, file, status: "refused", message: refusal, result: null };
    }
    switch (item.status) {
      case "queued":
        return { key, file, status: "queued", message: null, result: null };
      case "uploading":
        return { key, file, status: "uploading", message: null, result: null };
      case "done":
        return { key, file, status: "done", message: null, result: item.result };
      case "cancelled":
        return { key, file, status: "ready", message: null, result: null };
      default: {
        const c = classifyFailure(item.error, item.errorStatus ?? null);
        return { key, file, status: c.status, message: c.message, result: null };
      }
    }
  });
}

export interface Summary {
  total: number;
  done: number;
  /** Rows that will never be sent as they stand (error, refused, too-large). */
  failed: number;
  /** The failed rows a Retry can help (error only). */
  retryable: number;
  /** Rows still to send or in flight. */
  pending: number;
  /** Rows the Upload button will send. */
  sendable: number;
  /** Finished with at least one done and at least one not: "2 of 3 sent". */
  partial: boolean;
}

export function summarize(rows: readonly SendRow[]): Summary {
  const done = rows.filter((r) => r.status === "done").length;
  const failed = rows.filter((r) => r.status === "error" || r.status === "refused" || r.status === "too-large").length;
  const retryable = rows.filter((r) => r.status === "error").length;
  const pending = rows.filter((r) => r.status === "queued" || r.status === "uploading").length;
  const sendable = rows.filter((r) => r.status === "ready").length;
  return { total: rows.length, done, failed, retryable, pending, sendable, partial: pending === 0 && sendable === 0 && done > 0 && failed > 0 };
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}

/** The caption for a stored file's kb keep, honest about every status. */
export function keepCaption(kb: FileUploadAnswer["kb"]): string {
  if (kb.status === "stored") return kb.created === false ? "Already stored in kb" : "Stored in kb";
  if (kb.status === "skipped") return `Not kept in kb${kb.reason ? ` (${kb.reason})` : ""}`;
  return `kb keep failed${kb.reason ? `: ${kb.reason}` : ""}`;
}
