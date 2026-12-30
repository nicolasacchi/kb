// ATTACH - the one door for files that come into a terminal: a paste, a drop, the paperclip, "Upload files", the
// Files tab, a shared file. Each is uploaded and its reference is written on the prompt, a space after it, never
// Enter. The upload is the terminal's one queue (`files/uploadRunner.ts`); what is written is `promptRef.ts`.
//
// Nothing here is tied to a component: a panel that is left, or shown as its conversation, stops no upload.
// No file name and no path goes to a log.

import type { QueryClient } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { toast } from "../../lib/toast";
import { composerOf } from "../composeHere";
import { displayName } from "../files/displayName";
import { singleLine } from "../files/filesApi";
import { enqueueFiles } from "../files/uploadRunner";
import { harnessCaps } from "../harnessCaps";
import { DriveError, sendText } from "../phone/driveApi";
import { isPicture } from "../upload";
import { canPaste, planPastes } from "./promptRef";

export interface AttachOptions {
  harness: string;
  viewer?: string | null;
  /** Index the text of what kb keeps. */
  index?: boolean;
  /** Pictures are kept in kb too, as every other file is. */
  keepPictures?: boolean;
  qc?: QueryClient;
}

export interface AttachResult {
  /** Uploaded, and on the prompt. */
  written: FileUploadAnswer[];
  uploaded: FileUploadAnswer[];
  /** Refused or not uploaded; each has said why. */
  failed: number;
}

// ---- what stands on the prompt ----

const prompts = new Map<string, () => boolean>();

/** Terminal `termId` can say whether text stands right before its cursor. Returns what ends that. */
export function tellPrompt(termId: string, touches: () => boolean): () => void {
  prompts.set(termId, touches);
  return () => {
    if (prompts.get(termId) === touches) prompts.delete(termId);
  };
}

const touchesNow = (termId: string): boolean => prompts.get(termId)?.() ?? false;

// ---- the words ----

/** How a chip names files: the name of one, else how many. */
export function filesLabel(files: readonly Pick<FileUploadAnswer, "name">[]): string {
  return files.length === 1 ? displayName(files[0].name) : `${files.length} files`;
}

/** What is said once files are on the prompt. */
export function writtenSentence(harness: string, files: readonly FileUploadAnswer[]): string {
  const one = files.length === 1;
  const what = filesLabel(files);
  const said = harnessCaps(harness).readsRefs
    ? `${what} ${one ? "is" : "are"} on the prompt. Type your message, then send.`
    : `The ${one ? "path" : "paths"} of ${what} ${one ? "is" : "are"} on the prompt.`;
  return files.some((f) => f.kb?.status === "stored") ? `${said} A copy is kept in kb.` : said;
}

// ---- writing ----

const why = (e: unknown): string => (e instanceof DriveError ? e.detail : "Could not reach the terminal");

/**
 * Write the references of `files` on the prompt of `termId`, never Enter. Returns the files that were written.
 * Whatever is not, says so; a write that failed offers to try the rest again.
 */
export async function writeRefs(
  termId: string,
  files: readonly FileUploadAnswer[],
  opts: Pick<AttachOptions, "harness" | "viewer">,
): Promise<FileUploadAnswer[]> {
  for (const f of files) {
    if (!canPaste(f)) toast.err(`${displayName(f.name)}: That path has a ${singleLine(f.path) ? "control character" : "line break"} and cannot be pasted.`);
  }
  const written: FileUploadAnswer[] = [];
  const pastes = planPastes(opts.harness, files, touchesNow(termId));
  if (pastes.length === 0) return written;
  const refused = composerOf(termId)?.refuses() ?? null;
  if (refused !== null) {
    toast.err(`Uploaded. ${refused}`);
    return written;
  }
  const tell = (): void => {
    if (written.length > 0) composerOf(termId)?.attached(filesLabel(written), written.length);
  };
  const drive = { termId, harness: opts.harness, viewer: opts.viewer ?? null, confirm: async () => false };
  for (const [i, p] of pastes.entries()) {
    let failure: string | null = null;
    try {
      const r = await sendText(drive, p.text, { enter: false, toPrompt: true });
      if (r.kind !== "sent") failure = "it was not sent";
    } catch (e) {
      failure = why(e);
    }
    if (failure !== null) {
      const rest = pastes.slice(i).flatMap((x) => x.files);
      toast.err(`Uploaded, but not written on the prompt: ${failure}`, {
        label: "Try again",
        onClick: () => {
          void writeRefs(termId, rest, opts).then((again) => {
            if (again.length > 0) toast.ok(writtenSentence(opts.harness, again));
          });
        },
      });
      break;
    }
    written.push(...p.files);
  }
  tell();
  return written;
}

/** The writes of a terminal, one batch after the other in the order the batches came. */
const writing = new Map<string, Promise<unknown>>();
const watchers = new Set<() => void>();
const changed = (): void => {
  for (const w of [...watchers]) w();
};
const watch = (w: () => void): (() => void) => {
  watchers.add(w);
  return () => watchers.delete(w);
};

/** Files are on their way to this terminal's prompt, by whatever door: a message sent now would leave without them. */
export function filesOnTheWay(termId: string): boolean {
  return writing.has(termId);
}

export function useFilesOnTheWay(termId: string): boolean {
  return useSyncExternalStore(watch, () => filesOnTheWay(termId), () => false);
}

/** Upload `files` into the terminal and write their references on its prompt. Never rejects. */
export function attachFiles(termId: string, files: readonly File[], opts: AttachOptions): Promise<AttachResult> {
  if (files.length === 0) return Promise.resolve({ written: [], uploaded: [], failed: 0 });
  const keepOf = opts.keepPictures === true ? undefined : (f: File) => (isPicture(f) ? false : undefined);
  const batch = enqueueFiles(termId, files, opts.index === true, opts.qc, keepOf);
  const before = writing.get(termId) ?? Promise.resolve();
  const mine = before.then(async (): Promise<AttachResult> => {
    const { done, failed } = await batch;
    const written = done.length === 0 ? [] : await writeRefs(termId, done, opts);
    return { written, uploaded: done, failed };
  });
  writing.set(termId, mine);
  changed();
  void mine.finally(() => {
    if (writing.get(termId) !== mine) return;
    writing.delete(termId);
    changed();
  });
  return mine;
}

/** The name a browser gives every picture on the clipboard. */
const CLIPBOARD_NAME = /^image\.(png|jpe?g|gif|webp)$/i;

/** Pasted files, with the clipboard's one name for every picture told apart by the time of the paste. */
export function namePasted(files: readonly File[], now: Date = new Date()): File[] {
  const two = (n: number): string => String(n).padStart(2, "0");
  const time = `${two(now.getHours())}${two(now.getMinutes())}${two(now.getSeconds())}`;
  let n = 0;
  return files.map((f) => {
    const ext = CLIPBOARD_NAME.exec(f.name)?.[1];
    if (ext === undefined) return f;
    n += 1;
    return new File([f], `screenshot-${time}${n === 1 ? "" : `-${n}`}.${ext.toLowerCase()}`, { type: f.type });
  });
}
