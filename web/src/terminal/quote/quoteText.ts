// QUOTE - the form of a quote on the prompt. Pure.
//
// A short line stands in double quotes with a space behind it. Everything else is Markdown: each line begins with
// "> ", then an empty line, so that the person's own words stand under it. It is one paste (Claude Code shows more
// than two lines as one label, and the message has the whole text), except where one paste would be too large for
// the terminal's route, or would open omp's dialog for large pastes (`pasteLineLimit`).

import { pasteLineLimit, takesLines } from "../harnessCaps";

/** A longer text is refused. */
export const QUOTE_MAX_CHARS = 20_000;
export const QUOTE_MAX_LINES = 1_000;
/** A line up to this long is quoted in the line. */
export const ONE_LINE_MAX = 200;
/** One paste stays under what the server takes (32 KiB of UTF-8). */
const PASTE_MAX_BYTES = 30_000;
const TAB = 4;

export const NOTHING_TO_QUOTE = "There is no text to quote.";
export const NOTHING_TO_PUT = "There is no text in that message.";
export const TOO_LONG_TO_QUOTE = "That is too long to quote. Select a part of it.";
export const TOO_LONG_FOR_MESSAGE = "That is too long to quote in one message. Select a part of it.";
export const TOO_LONG_TO_PUT = "That message is too long to put on the prompt. Copy it instead.";
export const ONE_LINE_ONLY = "This program takes only one short line without double quotes.";

/** Tabs become the spaces they stand for: the programs replace them by their own number. */
function expandTabs(line: string): string {
  if (!line.includes("\t")) return line;
  let out = "";
  for (const ch of line) out += ch === "\t" ? " ".repeat(TAB - (out.length % TAB)) : ch;
  return out;
}

/** `text` as it can be pasted: no control characters, no blanks behind a line, no empty lines around it. */
export function tidyQuote(text: string): string {
  const lines = text
    .replace(/\r\n?|[\u2028\u2029]/g, "\n")
    // A colour of the terminal goes whole, not only its first byte.
    // eslint-disable-next-line no-control-regex
    .replace(/\u001b\[[0-?]*[ -/]*[@-~]/g, "")
    .replace(/\u00a0/g, " ")
    .split("\n")
    // eslint-disable-next-line no-control-regex
    .map((l) => expandTabs(l).replace(/[\u0000-\u001f\u007f-\u009f]/g, "").replace(/ +$/, ""));
  while (lines.length > 0 && lines[0] === "") lines.shift();
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  return lines.length === 1 ? lines[0].trim() : lines.join("\n");
}

export interface QuoteAt {
  harness: string;
  /** Bracketed paste is on; null while nobody knows. */
  brackets: boolean | null;
  /** Text stands on the cursor's row: the quote begins on a new line. */
  lead: boolean;
  /** A character stands right before the cursor: a program that takes one line only gets a space. */
  touches: boolean;
}

export type QuotePlan = { pastes: string[] } | { refused: string };

/** Why `text` cannot be quoted there, or null. */
export function quoteRefusal(text: string, harness: string, brackets: boolean | null): string | null {
  const plan = planQuote(text, { harness, brackets, lead: false, touches: false });
  return "refused" in plan ? plan.refused : null;
}

const bytes = (s: string): number => new TextEncoder().encode(s).length;

/** What is pasted to quote `text`, in order, or why nothing is. */
export function planQuote(text: string, at: QuoteAt): QuotePlan {
  const t = tidyQuote(text);
  if (t === "") return { refused: NOTHING_TO_QUOTE };
  const lines = t.split("\n");
  if (t.length > QUOTE_MAX_CHARS || lines.length > QUOTE_MAX_LINES) return { refused: TOO_LONG_TO_QUOTE };
  if (!takesLines(at.harness, at.brackets)) {
    // A line break would run what stands before it, and "> x" in a shell writes to a file.
    const one = lines.map((l) => l.trim()).filter((l) => l !== "").join(" ");
    if (one.length > ONE_LINE_MAX || one.includes('"')) return { refused: ONE_LINE_ONLY };
    return { pastes: [`${at.touches ? " " : ""}"${one}" `] };
  }
  // In the same paste: a line break on its own would be an Enter.
  const front = at.lead ? "\n" : "";
  if (lines.length === 1 && t.length <= ONE_LINE_MAX && !t.includes('"')) return { pastes: [`${front}"${t}" `] };

  const pastes = split(lines.map((l) => `> ${l}\n`), front, at.harness);
  return pastes === null ? { refused: TOO_LONG_TO_QUOTE } : { pastes: [...pastes.slice(0, -1), `${pastes[pastes.length - 1]}\n`] };
}

/** `text` as it is, every line of it: a message the person wrote before (WAYS-BUTTON). In order, or why it is not put there. */
export function planWhole(text: string, at: QuoteAt): QuotePlan {
  const t = tidyQuote(text);
  if (t === "") return { refused: NOTHING_TO_PUT };
  const lines = t.split("\n");
  if (t.length > QUOTE_MAX_CHARS || lines.length > QUOTE_MAX_LINES) return { refused: TOO_LONG_TO_PUT };
  if (!takesLines(at.harness, at.brackets)) return lines.length > 1 ? { refused: ONE_LINE_ONLY } : { pastes: [`${at.touches ? " " : ""}${t}`] };
  const last = lines.length - 1;
  const pastes = split(lines.map((l, i) => (i === last ? l : `${l}\n`)), at.lead ? "\n" : "", at.harness);
  return pastes === null ? { refused: TOO_LONG_TO_PUT } : { pastes };
}

/** `rows` behind `front`, in as few pastes as the program and the route take. Null: one row alone is too large. */
function split(rows: readonly string[], front: string, harness: string): string[] | null {
  const limit = pasteLineLimit(harness);
  const pastes: string[] = [];
  let part = front;
  let count = 0;
  let size = 0;
  for (const row of rows) {
    const more = bytes(row);
    if (more > PASTE_MAX_BYTES) return null;
    if (count > 0 && (count >= limit || size + more > PASTE_MAX_BYTES)) {
      pastes.push(part);
      part = "";
      count = 0;
      size = 0;
    }
    part += row;
    count += 1;
    size += more;
  }
  pastes.push(part);
  return pastes;
}
