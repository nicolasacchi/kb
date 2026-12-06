// CVTYPE - the submit classifier: only an Enter outside a bracketed paste closes the Conversation view.
import { describe, expect, it } from "vitest";
import { isSubmit } from "./convSend";

describe("isSubmit", () => {
  const SUBMIT: Array<[string, string]> = [
    ["a bare carriage return", "\r"],
    ["a line feed", "\n"],
    ["text then Enter", "hello\r"],
    ["an Enter after a closed paste span", "\x1b[200~a\nb\x1b[201~\r"],
    ["an Enter before a paste span", "\r\x1b[200~x\x1b[201~"],
  ];
  const KEEP: Array<[string, string]> = [
    ["nothing", ""],
    ["printable characters", "abc"],
    ["Backspace (DEL)", "\x7f"],
    ["an arrow key", "\x1b[A"],
    ["an application-mode arrow", "\x1bOB"],
    ["Shift+Enter (CSI-u)", "\x1b[13;2u"],
    ["Alt+Enter (ESC CR) is a newline in the prompt", "\x1b\r"],
    ["a multi-line bracketed paste", "\x1b[200~line one\r\nline two\x1b[201~"],
    ["a bracketed paste whose end arrives in a later frame", "\x1b[200~line one\nline two"],
    ["a Home / End / Delete sequence", "\x1b[H\x1b[F\x1b[3~"],
  ];
  it.each(SUBMIT)("%s submits", (_n, bytes) => expect(isSubmit(bytes)).toBe(true));
  it.each(KEEP)("%s does not submit", (_n, bytes) => expect(isSubmit(bytes)).toBe(false));
});
