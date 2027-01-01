// Files that come in through the Files tab: sent, and written on the terminal's prompt, never with Enter.

import { useCallback, useSyncExternalStore } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { toast } from "../../lib/toast";
import { attachAgain, attachFiles, writtenSentence, type AttachOptions, type AttachResult } from "../attach/attach";
import { askFocus } from "../focusIntent";
import { useTermRail } from "../rail/context";
import type { QueueItem } from "./uploadQueue";

const KEY = "kb.term.files.searchable";
const readers = new Set<() => void>();

/** "Searchable in kb": on until he says otherwise in this browser; it holds for all that is added. */
export function readSearchable(): boolean {
  try {
    return globalThis.localStorage?.getItem(KEY) !== "0";
  } catch {
    return true;
  }
}

export function writeSearchable(on: boolean): void {
  try {
    globalThis.localStorage?.setItem(KEY, on ? "1" : "0");
  } catch {
    // Without storage it holds for nothing, and the tick stays where it is.
  }
  for (const r of [...readers]) r();
}

export function useSearchable(): boolean {
  return useSyncExternalStore(
    (l) => {
      readers.add(l);
      return () => readers.delete(l);
    },
    readSearchable,
  );
}

/** kb has a place for files; true while that is not known. */
export const keepsFiles = (): boolean => knownIdentity()?.terminal?.files !== null;

/** `send` with what it needs of this terminal, and what is said and done once the files are on the prompt. */
function useBring(): (send: (termId: string, opts: AttachOptions) => Promise<AttachResult>) => Promise<AttachResult> {
  const qc = useQueryClient();
  const { termId, harness, onPasted } = useTermRail();
  return useCallback(
    async (send) => {
      // The computer: the keyboard goes to the prompt at once. The phone has its sheet over the terminal until then.
      if (onPasted === undefined) askFocus(termId);
      const r = await send(termId, { harness, qc });
      if (r.written.length > 0) {
        toast.ok(writtenSentence(harness, r.written));
        onPasted?.();
      }
      return r;
    },
    [qc, termId, harness, onPasted],
  );
}

export function useRailUpload(): (files: readonly File[]) => Promise<AttachResult> {
  const bring = useBring();
  return useCallback((files) => bring((termId, opts) => attachFiles(termId, files, { ...opts, index: readSearchable() })), [bring]);
}

/** "Try again" on files of the list: each goes from its own row, kept as it was when it was added. */
export function useRailAgain(): (items: readonly QueueItem[]) => Promise<AttachResult> {
  const bring = useBring();
  return useCallback((items) => bring((termId, opts) => attachAgain(termId, items.map((i) => i.id), opts)), [bring]);
}
