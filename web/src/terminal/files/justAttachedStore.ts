// The picture that was just uploaded, pasted or dropped into a terminal, until it is closed, seen in the Files tab or
// sent with the message. The runner of the uploads says it (`uploadRunner.ts`); the right panel, its mini strip and the
// phone's dock show it. In memory, one per terminal, the same for every program.

import { useSyncExternalStore } from "react";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { shortName } from "./attachedModel";
import { openKind } from "./fileKinds";

export interface JustAttached {
  /** Its name in the terminal's `up/` folder. */
  readonly stored: string;
  readonly name: string;
  readonly bytes: number;
  /** So many other pictures came with it. */
  readonly more: number;
}

const pictures = new Map<string, JustAttached>();
/** "Show in Files" was pressed: the list of attached files comes into view, with the keyboard when that pressed it. */
const wanted = new Map<string, "look" | "focus">();
const listeners = new Set<() => void>();
const tell = (): void => {
  for (const l of [...listeners]) l();
};
const subscribe = (l: () => void): (() => void) => {
  listeners.add(l);
  return () => listeners.delete(l);
};

const baseName = (path: string): string => path.slice(path.lastIndexOf("/") + 1);

/** These files were stored, in this order. The last picture among them is shown; other files change nothing. */
export function noteAttached(termId: string, done: readonly Pick<FileUploadAnswer, "path" | "bytes">[]): void {
  const pics = done.filter((f) => openKind(baseName(f.path)) === "picture");
  const last = pics.at(-1);
  if (last === undefined) return;
  const stored = baseName(last.path);
  pictures.set(termId, { stored, name: shortName(stored), bytes: last.bytes, more: pics.length - 1 });
  tell();
}

/** It was closed, the Files tab was opened, or the message went. */
export function dismissJustAttached(termId: string): void {
  if (pictures.delete(termId)) tell();
}

/** This file is gone from the terminal: its card goes with it. */
export function dropJustAttached(termId: string, stored: string): void {
  if (pictures.get(termId)?.stored === stored) dismissJustAttached(termId);
}

export function useJustAttached(termId: string): JustAttached | null {
  return useSyncExternalStore(subscribe, () => pictures.get(termId) ?? null, () => null);
}

/** Ask the Files tab to bring the attached files into view. */
export function wantAttached(termId: string, how: "look" | "focus"): void {
  wanted.set(termId, how);
  tell();
}

export function attachedShown(termId: string): void {
  if (wanted.delete(termId)) tell();
}

export function useWantAttached(termId: string): "look" | "focus" | null {
  return useSyncExternalStore(subscribe, () => wanted.get(termId) ?? null, () => null);
}

export function resetJustAttached(): void {
  pictures.clear();
  wanted.clear();
  tell();
}
