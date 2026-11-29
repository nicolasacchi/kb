// FXKEPT — "Send to this terminal" for a kept file: fetch the stored original
// through the kept door, then upload it into THIS terminal's up/ directory
// through the existing `POST …/files` route with indexing off, and hand back
// the server's answer (the runner path to paste). The bytes live only in this
// call's closure: never in TanStack, storage or a module variable. Nothing
// here triggers a keep step; the server's own dedupe answers a byte-identical
// re-send.

import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { KeptFile } from "../../api/generated/KeptFile";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import { DriveError, driveError, url } from "../phone/driveApi";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES, uploadFile, type UploadTransport } from "./filesApi";

export async function sendKeptToTerminal(
  termId: string,
  item: Pick<KeptFile, "id" | "name" | "size" | "mime">,
  opts: { transport?: UploadTransport; signal?: AbortSignal } = {},
): Promise<FileUploadAnswer> {
  // Over the cap is refused before any request.
  if (item.size > FILE_MAX_BYTES) throw new DriveError(0, null, FILE_CAP_MESSAGE);
  const res = await fetch(url(termId, `kept/${encodeURIComponent(item.id)}`), {
    headers: { [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    signal: opts.signal,
  });
  if (!res.ok) throw await driveError(res);
  const buf = new Uint8Array(await res.arrayBuffer());
  if (buf.byteLength > FILE_MAX_BYTES) throw new DriveError(0, null, FILE_CAP_MESSAGE);
  const file = new File([buf], item.name === "" ? "file" : item.name, { type: item.mime ?? "" });
  return uploadFile(termId, file, { index: false, transport: opts.transport, signal: opts.signal });
}
