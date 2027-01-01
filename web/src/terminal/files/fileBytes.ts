// What a file is, by its bytes: a text whatever its name, a PDF, or something that only another program can open. A
// long text is read up to a limit and no further. The door is the terminal's own (`filesApi.ts`): it answers an
// attachment, and nothing here gives the browser a type to run.

import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "../../api/terms";
import { driveError } from "../phone/driveApi";
import { FILE_MAX_BYTES } from "./filesApi";

export type FileContent =
  /** `cut`: only the start of it. */
  | { readonly is: "text"; readonly text: string; readonly cut: boolean }
  | { readonly is: "pdf"; readonly bytes: Uint8Array }
  /** `what`: a word for people, null when the bytes do not say. */
  | { readonly is: "binary"; readonly what: string | null };

/** So much of a file says whether it is text. */
const SAMPLE = 8192;

const ascii = (s: string): number[] => Array.from(s, (c) => c.charCodeAt(0));
/** What the first bytes say. `at`: where they stand. */
const SIGNS: ReadonlyArray<{ readonly at?: number; readonly bytes: readonly number[]; readonly what: string }> = [
  { bytes: [0x50, 0x4b, 0x03, 0x04], what: "a ZIP archive or an Office document" },
  { bytes: [0x1f, 0x8b], what: "a compressed file (gzip)" },
  { bytes: [0x28, 0xb5, 0x2f, 0xfd], what: "a compressed file (zstd)" },
  { bytes: [0xfd, 0x37, 0x7a, 0x58, 0x5a], what: "a compressed file (xz)" },
  { bytes: [0x37, 0x7a, 0xbc, 0xaf], what: "a 7z archive" },
  { bytes: ascii("SQLite format 3"), what: "an SQLite database" },
  { bytes: [0x7f, 0x45, 0x4c, 0x46], what: "a program" },
  { bytes: [0x89, 0x50, 0x4e, 0x47], what: "a picture (PNG)" },
  { bytes: [0xff, 0xd8, 0xff], what: "a picture (JPEG)" },
  { bytes: ascii("%PDF-"), what: "a PDF document" },
  { bytes: ascii("wOF"), what: "a font" },
  { bytes: ascii("ID3"), what: "a sound file" },
  { at: 4, bytes: ascii("ftyp"), what: "a video" },
];

const has = (all: Uint8Array, bytes: readonly number[], at = 0): boolean => bytes.every((b, i) => all[at + i] === b);
const isPdf = (all: Uint8Array): boolean => has(all, ascii("%PDF-"));

/** Bytes no text has: a zero, or many control characters. A tab, a line end, a page end, Escape and Backspace are in logs. */
function looksBinary(all: Uint8Array): boolean {
  const sample = all.subarray(0, SAMPLE);
  let odd = 0;
  for (const b of sample) {
    if (b === 0) return true;
    if (b < 32 && !(b >= 8 && b <= 13) && b !== 27) odd += 1;
  }
  return odd > sample.length / 50;
}

function decode(all: Uint8Array, cut: boolean): string {
  const as = (label: string, fatal: boolean): string => new TextDecoder(label, { fatal }).decode(all, { stream: cut });
  if (has(all, [0xff, 0xfe])) return as("utf-16le", false);
  if (has(all, [0xfe, 0xff])) return as("utf-16be", false);
  try {
    // A cut in the middle of a character is no error: with `stream` its first bytes wait.
    return as("utf-8", true);
  } catch {
    // One broken character in a long log does not make it another encoding: every other letter of it would be wrong.
    const text = as("utf-8", false);
    let broken = 0;
    // What is not ASCII and was read well.
    let good = 0;
    for (let i = 0; i < text.length; i += 1) {
      const c = text.charCodeAt(i);
      if (c === 0xfffd) broken += 1;
      else if (c > 127) good += 1;
    }
    return good > broken ? text : as("windows-1252", false);
  }
}

/** `cut`: there is more of the file than these bytes. */
export function contentOf(all: Uint8Array, cut = false): FileContent {
  if (isPdf(all) && !cut) return { is: "pdf", bytes: all };
  const wide = has(all, [0xff, 0xfe]) || has(all, [0xfe, 0xff]);
  if (isPdf(all) || (!wide && looksBinary(all))) return { is: "binary", what: SIGNS.find((s) => has(all, s.bytes, s.at))?.what ?? null };
  const text = decode(all, cut);
  // A cut text ends with a whole line.
  const end = cut ? text.lastIndexOf("\n") + 1 : 0;
  return { is: "text", text: end > 0 ? text.slice(0, end) : text, cut };
}

/** The file at `href`: of a text at most `max` bytes, a PDF whole. */
export async function readContent(href: string, signal: AbortSignal, max: number): Promise<FileContent> {
  const res = await fetch(href, { headers: { [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE }, signal });
  if (!res.ok) throw await driveError(res);
  const parts: Uint8Array[] = [];
  let size = 0;
  let limit = max;
  const reader = res.body?.getReader();
  while (reader !== undefined) {
    const { done, value } = await reader.read();
    if (done) break;
    if (size === 0 && isPdf(value)) limit = FILE_MAX_BYTES;
    parts.push(value);
    size += value.byteLength;
    if (size > limit) {
      void reader.cancel().catch(() => undefined);
      break;
    }
  }
  const all = new Uint8Array(size);
  let at = 0;
  for (const p of parts) {
    all.set(p, at);
    at += p.byteLength;
  }
  return contentOf(all.subarray(0, limit), size > limit);
}
