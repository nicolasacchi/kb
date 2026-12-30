// What was typed or pasted while the terminal had no connection. It is kept as text, shown beside the terminal
// (`HeldText.tsx`), and goes into the prompt only when the reader says so: by the time the link is back the
// program may be on another screen.
//
// So only text is kept. Enter, control keys and escape sequences are not: nobody can say what they would do then.
// Backspace takes the last character off again, and an Enter leaves a space between what stands on either side.
//
// In memory only, in the engine of its terminal: never in a log, in storage, or at the server before Send.

/** No more than this is kept (UTF-8 bytes). What does not fit is refused whole: half a paste is no use. */
export const HELD_MAX_BYTES = 4096;

export interface HeldInput {
  text: string;
  /** The newest piece did not fit. */
  full: boolean;
}

// eslint-disable-next-line no-control-regex
const PASTED = /^\x1b\[200~([\s\S]*?)(?:\x1b\[201~)?$/;

const bytesOf = (text: string): number => new TextEncoder().encode(text).length;

/** What is kept after `data` came from the keyboard or the clipboard. The same object when that changes nothing. */
export function holdInput(held: HeldInput | null, data: string): HeldInput | null {
  const pasted = PASTED.exec(data);
  // An arrow, Alt and a letter, a mouse report.
  if (pasted === null && data.startsWith("\x1b")) return held;
  const before = held?.text ?? "";
  // One key, or a piece of text with its own lines.
  const piece = pasted !== null || data.length > 1;
  const kept = [...before];
  for (const ch of (pasted?.[1] ?? data).replace(/\r\n?/g, "\n")) {
    const code = ch.codePointAt(0) ?? 0;
    if (code === 0x7f || code === 0x08) {
      if (pasted === null) kept.pop();
    } else if (ch === "\n") {
      if (piece) kept.push(ch);
      else if (kept.length > 0 && !/\s/.test(kept[kept.length - 1])) kept.push(" ");
    } else if (ch === "\t") {
      if (piece) kept.push(ch);
    } else if (code >= 0x20 && !(code >= 0x80 && code <= 0x9f)) kept.push(ch);
  }
  const text = kept.join("");
  if (text === before) return held;
  if (text.length > before.length && bytesOf(text) > HELD_MAX_BYTES) return { text: before, full: true };
  return text === "" ? null : { text, full: false };
}

/**
 * What Send types. It never presses Enter: the line breaks at the end go, and the ones inside stay only where the
 * program takes a paste as one piece (`bracketed`). Elsewhere each would be an Enter, and a tab would complete.
 */
export function heldToSend(held: HeldInput, bracketed: boolean): string {
  const text = held.text.replace(/\n+$/, "");
  if (text === "") return "";
  if (bracketed) return `\x1b[200~${text.replace(/\n/g, "\r")}\x1b[201~`;
  return text.replace(/[ \t]*\n+[ \t]*/g, " ").replace(/\t/g, " ");
}
