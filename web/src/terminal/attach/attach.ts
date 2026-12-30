// ATTACH - the one door for files that come into a terminal: a paste, a drop, the paperclip, "Upload files", the
// Files tab, a shared file. Each is uploaded and its reference is written on the prompt, a space after it, never
// Enter. The upload is the terminal's one queue (`files/uploadRunner.ts`); what is written is `promptRef.ts`.
//
// Nothing here is tied to a component: a panel that is left, or shown as its conversation, stops no upload.
// While the terminal's agent asks, nothing is written: a question form takes a paste as its answer or drops it.
// No file name and no path goes to a log.

import type { QueryClient } from "@tanstack/react-query";
import { useSyncExternalStore } from "react";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { LiveStatusRow } from "../../api/sessions";
import { readTermScreen } from "../../api/terms";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { toast } from "../../lib/toast";
import { composerOf } from "../composeHere";
import { displayName } from "../files/displayName";
import { singleLine } from "../files/filesApi";
import { enqueueFiles } from "../files/uploadRunner";
import { agentName, harnessCaps, unblocksLate } from "../harnessCaps";
import { DriveError, sendText } from "../phone/driveApi";
import { atInputBox, canPaste, planPastes, tooLargeAsPicture } from "./promptRef";

export interface AttachOptions {
  harness: string;
  viewer?: string | null;
  /** Index the text of what kb keeps. */
  index?: boolean;
  qc?: QueryClient;
}

/** What is written of a file and said about it. The answer of an upload is one. */
export type WrittenFile = Pick<FileUploadAnswer, "path" | "name"> & { kind?: string; bytes?: number; kb?: FileUploadAnswer["kb"] };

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

// ---- the agent's question ----

export const AGENT_ASKS = "The agent waits for your answer.";
/** A screen that takes longer counts as not read. */
const SCREEN_WAIT_MS = 5000;

/**
 * The agent of the terminal asks something now. Its live row says so, read from the rows the page keeps, whether or
 * not anybody renders them. A row that says blocked can be old where the agent does not report the answer (Claude:
 * a refused permission stays blocked until the next message, an approved one until its tool has ended). There the
 * screen decides: with the input box on it and no question, nothing is asked. A screen that is not read, or shows
 * neither, leaves it at what the row says.
 */
export async function agentAsks(qc: QueryClient | undefined, termId: string): Promise<boolean> {
  const row = qc?.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.term === termId);
  if (row?.blocked !== true) return false;
  if (!unblocksLate(row.harness)) return true;
  try {
    const seen = await readTermScreen(termId, AbortSignal.timeout(SCREEN_WAIT_MS));
    return seen.prompt !== undefined || seen.promptCut === true || !atInputBox(seen.text);
  } catch {
    return true;
  }
}

// ---- the words ----

/** How a chip names files: the name of one, else how many. */
export function filesLabel(files: readonly Pick<FileUploadAnswer, "name">[]): string {
  return files.length === 1 ? displayName(files[0].name) : `${files.length} files`;
}

/** What is said once files are on the prompt. */
export function writtenSentence(harness: string, files: readonly WrittenFile[]): string {
  const big = files.filter((f) => tooLargeAsPicture(harness, f));
  const rest = files.filter((f) => !big.includes(f));
  const said: string[] = [];
  if (rest.length > 0) {
    const one = rest.length === 1;
    const what = filesLabel(rest);
    said.push(
      harnessCaps(harness).readsRefs
        ? `${what} ${one ? "is" : "are"} on the prompt.`
        : `The ${one ? "path" : "paths"} of ${what} ${one ? "is" : "are"} on the prompt.`,
    );
  }
  if (big.length > 0) {
    const one = big.length === 1;
    said.push(
      `${filesLabel(big)} ${one ? "is" : "are"} too large for ${agentName(harness)} to see as ${one ? "a picture; its path is" : "pictures; their paths are"} on the prompt.`,
    );
  }
  if (harnessCaps(harness).readsRefs) said.push("Type your message, then send.");
  if (files.some((f) => f.kb?.status === "stored")) said.push("A copy is kept in kb.");
  return said.join(" ");
}

// ---- writing ----

const why = (e: unknown): string => (e instanceof DriveError ? e.detail : "Could not reach the terminal");

/**
 * Write the references of `files` on the prompt of `termId`, never Enter. Returns the files that were written.
 * Whatever is not, says so; a write that failed, or that the agent's question held back, offers to try the rest
 * again. `qc` holds the live rows that say whether the agent asks.
 */
export async function writeRefs<T extends WrittenFile>(
  termId: string,
  files: readonly T[],
  opts: Pick<AttachOptions, "harness" | "viewer"> & { qc: QueryClient | undefined },
): Promise<T[]> {
  for (const f of files) {
    if (!canPaste(f)) toast.err(`${displayName(f.name)}: That path has a ${singleLine(f.path) ? "control character" : "line break"} and cannot be pasted.`);
  }
  const written: T[] = [];
  const pastes = planPastes(opts.harness, files, touchesNow(termId));
  if (pastes.length === 0) return written;
  const tell = (): void => {
    if (written.length > 0) composerOf(termId)?.attached(filesLabel(written), written.length);
  };
  const drive = { termId, harness: opts.harness, viewer: opts.viewer ?? null, confirm: async () => false };
  for (const [i, p] of pastes.entries()) {
    const offer = (said: string): void => {
      const rest = pastes.slice(i).flatMap((x) => x.files);
      toast.err(said, {
        label: "Try again",
        onClick: () => {
          void writeRefs(termId, rest, opts).then((again) => {
            if (again.length > 0) toast.ok(writtenSentence(opts.harness, again));
          });
        },
      });
    };
    // Asked before every paste: a question may come up between two. Without its terminal the conversation knows;
    // otherwise the terminal's live row does, and its screen where the row can be old.
    const composer = composerOf(termId);
    const refused = composer !== null ? composer.refuses() : (await agentAsks(opts.qc, termId)) ? AGENT_ASKS : null;
    if (refused !== null) {
      offer(`Uploaded. ${refused}`);
      break;
    }
    let failure: string | null = null;
    try {
      const r = await sendText(drive, p.text, { enter: false, toPrompt: true });
      if (r.kind !== "sent") failure = "it was not sent";
    } catch (e) {
      failure = why(e);
    }
    if (failure !== null) {
      offer(`Uploaded, but not written on the prompt: ${failure}`);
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
  const batch = enqueueFiles(termId, files, opts.index === true, opts.qc);
  const before = writing.get(termId) ?? Promise.resolve();
  const mine = before.then(async (): Promise<AttachResult> => {
    const { done, failed } = await batch;
    const written = done.length === 0 ? [] : await writeRefs(termId, done, { harness: opts.harness, viewer: opts.viewer, qc: opts.qc });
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
