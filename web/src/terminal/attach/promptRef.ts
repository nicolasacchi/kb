// ATTACH - what is written on a terminal's prompt for files that were uploaded for it. Pure.
//
// Claude Code and omp turn a paste that holds ONLY bare absolute picture paths, joined by a space and with one at
// the end, into picture chips. With words around it, with `@` in front, or (omp) with one path of another file in
// the same paste, it stays text. So the pictures go in a paste of their own. `@path` stays text and is read with
// the message; a message sent while omp works carries the path only, and omp opens the file itself. The space at
// the end closes the program's file list, which would take the first Enter.

import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import { hasControl, shellQuotePath } from "../files/filesApi";
import { harnessCaps, pictureMaxBytes } from "../harnessCaps";

/** An answer of the upload. An older server may not say the kind. */
export type RefFile = Pick<FileUploadAnswer, "path"> & { kind?: string; bytes?: number };

/** One paste and the files it names. */
export interface PlannedPaste<T> {
  text: string;
  files: T[];
}

/** The path can be written to a terminal at all. */
export const canPaste = (f: RefFile): boolean => !hasControl(f.path);

/** A picture the program will not take as one: its path stays on the prompt as text. */
export function tooLargeAsPicture(harness: string, f: RefFile): boolean {
  const max = pictureMaxBytes(harness);
  return f.kind === "image" && max !== null && (f.bytes ?? 0) > max;
}

const mention = (f: RefFile): string =>
  (f.kind === "text" || f.kind === "pdf") && shellQuotePath(f.path) === f.path ? `@${f.path}` : f.path;

const line = (words: readonly string[]): string => `${words.join(" ")} `;

/** `promptPastes`, with the files of each paste. */
export function planPastes<T extends RefFile>(harness: string, files: readonly T[], touches: boolean): PlannedPaste<T>[] {
  const ok = files.filter(canPaste);
  if (ok.length === 0) return [];
  const lead = touches ? " " : "";
  if (!harnessCaps(harness).readsRefs) return [{ text: lead + line(ok.map((f) => shellQuotePath(f.path))), files: ok }];
  const pictures = ok.filter((f) => f.kind === "image");
  const others = ok.filter((f) => f.kind !== "image");
  const out: PlannedPaste<T>[] = [];
  // Never a space in front: it would be no picture paste any more, and the program sets the chip apart itself.
  if (pictures.length > 0) out.push({ text: line(pictures.map((f) => f.path)), files: pictures });
  // A picture that is refused leaves its bare path with no space behind it: a mention would run into it.
  const apart = out.length === 0 ? lead : pictures.some((f) => tooLargeAsPicture(harness, f)) ? " " : "";
  if (others.length > 0) out.push({ text: apart + line(others.map(mention)), files: others });
  return out;
}

/**
 * The pastes to send for `files`, in order. `touches`: a visible character stands right before the cursor. A path
 * with a control character is left out (`canPaste`); the caller says so.
 */
export function promptPastes(harness: string, files: readonly RefFile[], touches: boolean): string[] {
  return planPastes(harness, files, touches).map((p) => p.text);
}

/** Mostly dashes from the first column on: the lines above and below Claude's input box (one may hold a title). */
function isRule(row: string): boolean {
  const chars = [...row.trimEnd()];
  const dashes = chars.filter((c) => c === "\u2500").length;
  return chars[0] === "\u2500" && dashes >= 20 && dashes * 5 >= chars.length * 4;
}

/**
 * The last thing on Claude's `screen` is the box one types in. A question stands in its place: one may draw a rule
 * above a marked option, but none below it.
 */
export function atInputBox(screen: string): boolean {
  const rows = screen.split("\n");
  const ruleBefore = (end: number): number => {
    let at = end - 1;
    while (at >= 0 && !isRule(rows[at])) at -= 1;
    return at;
  };
  const top = ruleBefore(ruleBefore(rows.length));
  return top >= 0 && /^[\u276f!](\s|$)/.test(rows[top + 1]);
}

/** The slice of a terminal this reads (xterm's own shape). */
export interface CursorTerm {
  readonly buffer: {
    readonly active: {
      readonly baseY: number;
      readonly cursorY: number;
      readonly cursorX: number;
      getLine(y: number): { getCell(x: number): { getChars(): string; getWidth?(): number } | undefined } | undefined;
    };
  };
}

/** What may stand before the person's text on the prompt's row: a frame, then the prompt's sign. */
const PROMPT_SIGN = /^[\s\u2500-\u257f]*(?:[❯›>!](?=\s|$))?[\s\u2500-\u257f]*/;

/**
 * Text of the person stands on the cursor's row, before the cursor (`cursorTouchesText` looks at one cell: a space
 * at the end of the text hides it). What is right of the cursor says nothing: an empty prompt has a hint there.
 */
export function cursorRowHasText(term: CursorTerm | null | undefined): boolean {
  if (!term) return false;
  const b = term.buffer.active;
  const row = b.getLine(b.baseY + b.cursorY);
  let before = "";
  for (let x = 0; x < b.cursorX; x += 1) {
    const cell = row?.getCell(x);
    if (cell?.getWidth?.() !== 0) before += cell?.getChars() || " ";
  }
  return before.replace(PROMPT_SIGN, "") !== "";
}

/** The cell before the cursor holds something to keep apart from: not blank, and not the frame of an input box. */
export function cursorTouchesText(term: CursorTerm | null | undefined): boolean {
  if (!term) return false;
  const b = term.buffer.active;
  const row = b.getLine(b.baseY + b.cursorY);
  let x = b.cursorX - 1;
  // The second half of a wide character is a cell of its own, with no width.
  if (x > 0 && row?.getCell(x)?.getWidth?.() === 0) x -= 1;
  if (x < 0) return false;
  const chars = row?.getCell(x)?.getChars() ?? "";
  return chars.trim() !== "" && !/^[\u2500-\u257f]/.test(chars);
}
