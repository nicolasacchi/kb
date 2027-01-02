// PHIN2 - the typed-line mirror and the one guarded Enter of direct typing.
//
// The mirror holds the code points sent since the last Enter, Ctrl-C, Ctrl-U or
// Esc (Backspace pops one). It is shared by the soft-keyboard proxy and the key
// bar, so a `/bg` typed on one and confirmed with Enter on the other is still
// seen. This is a CONVENTION guard, like the one in `guards.ts` it asks: a
// pasted line or a moved cursor makes the mirror lossy. Typed text lives in
// memory only and is never persisted.

import type { ConfirmFn } from "./driveApi";
import { needsConfirm } from "./guards";
import { lineFact, reduceLineFact } from "./lineFact";

export interface DirectLine {
  /** The harness and the confirm host the Enter guard asks (call on every render; cheap). */
  configure(harness: string, confirm: ConfirmFn | null, termId?: string): void;
  text(): string;
  /** Account for bytes that went out (text, DEL, \r, control bytes). Escape sequences are ignored. */
  feed(bytes: string): void;
  /** Clear the mirror. Does nothing while an Enter confirm is pending (the operator keeps the text). */
  reset(): void;
  /** Keys went out that the typing field knows nothing of (the key bar, text that was kept, a message): the cursor may stand elsewhere now. */
  elsewhere(): void;
  /** Who is told of it: the typing field that is mounted. */
  onElsewhere: (() => void) | null;
  readonly pending: boolean;
  /**
   * An Enter. `sendCr` runs now when the line needs no confirm, else after the
   * operator confirms; declined, or no confirm host, drops it (fail closed) and
   * keeps the line. While a confirm is pending further Enters are dropped.
   * `sendCr` returns false when nothing went out (the line is then kept).
   */
  enter(sendCr: () => boolean): void;
}

export function createDirectLine(): DirectLine {
  let cps: string[] = [];
  let pending = false;
  let harness = "";
  let confirm: ConfirmFn | null = null;
  let termId: string | null = null;
  const line: DirectLine = {
    onElsewhere: null,
    elsewhere: () => line.onElsewhere?.(),
    configure(h, c, id) {
      harness = h;
      confirm = c;
      if (termId !== (id ?? null) && id) lineFact.tell(id, () => line.elsewhere());
      termId = id ?? null;
    },
    text: () => cps.join(""),
    feed(bytes) {
      if (bytes.length > 1 && (bytes.startsWith("\x1b[") || bytes.startsWith("\x1bO"))) return;
      let fact = termId === null ? false : lineFact.get(termId);
      for (const ch of bytes) {
        const c = ch.codePointAt(0) ?? 0;
        if (c === 0x7f) {
          cps.pop();
          fact = reduceLineFact(fact, { kind: "backspace" });
        } else if (c === 0x0d) {
          cps = [];
          fact = reduceLineFact(fact, { kind: "submit" });
        } else if (c === 0x03 || c === 0x15 || c === 0x1b) {
          cps = [];
          fact = reduceLineFact(fact, { kind: c === 0x03 ? "ctrl-c" : c === 0x15 ? "ctrl-u" : "esc" });
        } else if (c >= 0x20) {
          // Any printable byte sets the fact, including a digit/y/n (the REST path's keyLineEvent treats
          // those choice keys as untracked). The direct bar sends none today; this errs toward not asking.
          cps.push(ch);
          fact = reduceLineFact(fact, { kind: "typed" });
        }
      }
      if (termId !== null) lineFact.set(termId, fact);
    },
    reset() {
      if (!pending) cps = [];
    },
    get pending() {
      return pending;
    },
    enter(sendCr) {
      if (pending) return;
      const sent = (): boolean => {
        const ok = sendCr();
        if (ok && termId !== null) lineFact.feed(termId, { kind: "submit" });
        return ok;
      };
      const copy = needsConfirm(harness, { kind: "text", text: cps.join("") });
      if (copy === null) {
        if (sent()) cps = [];
        return;
      }
      if (confirm === null) return;
      pending = true;
      confirm(copy).then(
        (ok) => {
          pending = false;
          if (ok && sent()) cps = [];
        },
        () => {
          pending = false;
        },
      );
    },
  };
  return line;
}
