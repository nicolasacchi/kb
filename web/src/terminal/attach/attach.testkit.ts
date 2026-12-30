// ATTACH - an upload's answer and a wait for the tests. Not a test file.

import { act } from "react";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { TransportResponse } from "../files/filesApi";

/** What the server answers for a stored file. The runner's path of `a.txt` is `/up/a.txt`. */
export function answered(name: string, kind = "text", kept = false): FileUploadAnswer {
  return {
    path: `/up/${name}`,
    name,
    bytes: 4,
    kind,
    sha256: "0".repeat(64),
    mime: null,
    kb: { status: kept ? "stored" : "skipped", reason: null, id: null, stub_rel: null, created: null, inlined: null },
  } as FileUploadAnswer;
}

export const okAnswer = (body: unknown): TransportResponse => ({ status: 200, statusText: "OK", text: JSON.stringify(body) });

/** The kind the runner finds for a name these tests use. */
export const kindOf = (name: string): string =>
  /\.(png|jpe?g|gif|webp)$/i.test(name) ? "image" : /\.pdf$/i.test(name) ? "pdf" : /\.(txt|md|log)$/i.test(name) ? "text" : "opaque";

/** Let everything run until `check` passes; its last failure is thrown. */
export async function until(check: () => void): Promise<void> {
  for (let i = 0; ; i += 1) {
    try {
      check();
      return;
    } catch (e) {
      if (i >= 100) throw e;
    }
    await act(async () => {
      await new Promise<void>((r) => setTimeout(r, 2));
    });
  }
}

/** Long enough for whatever would still come. */
export async function idle(): Promise<void> {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await new Promise<void>((r) => setTimeout(r, 2));
    });
  }
}
