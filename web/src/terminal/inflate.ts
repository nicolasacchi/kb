// Large binary frames that the daemon compressed (asked for with `deflate=1`
// on the WebSocket URL; the format is `splitDeflated` in wire.ts).
//
// Expanding is asynchronous in the browser, and the order of frames is part of
// the protocol. So every event of the socket goes through `inOrder`: while a
// frame is being expanded, whatever arrives after it waits, the close included.
// With nothing to expand an event passes at once, in the same call as before.

import type { SocketHandlers } from "./session";
import { splitDeflated } from "./wire";

/** Expand `body` into `into`. Rejects unless it fills `into` exactly. */
export type Inflate = (body: Uint8Array, into: Uint8Array) => Promise<void>;

const noop = (): void => {};

async function inflateInto(body: Uint8Array, into: Uint8Array): Promise<void> {
  const stream = new DecompressionStream("deflate-raw");
  const writer = stream.writable.getWriter();
  // A broken body fails the reads below as well; here it must only not go unhandled.
  writer.write(body as Uint8Array<ArrayBuffer>).catch(noop);
  writer.close().catch(noop);
  const reader = stream.readable.getReader();
  let at = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    if (value.length > into.length - at) {
      // More than declared: stop here, however much more there is.
      reader.cancel().catch(noop);
      throw new Error("compressed frame is longer than it says");
    }
    into.set(value, at);
    at += value.length;
  }
  if (at !== into.length) throw new Error("compressed frame is shorter than it says");
}

/** How this browser expands a frame, or undefined when it cannot (it then asks for plain frames). */
export function inflater(): Inflate | undefined {
  try {
    // An older browser knows the class without this format, and throws.
    new DecompressionStream("deflate-raw");
    return inflateInto;
  } catch {
    return undefined;
  }
}

/**
 * `next`, fed with plain frames in the order they arrived. Several frames may
 * be expanded at the same time; each is handed on as soon as all before it are.
 * A frame that cannot be expanded calls `onBroken` and reaches `next` as an
 * empty frame, which is a protocol error there: it rejoins.
 */
export function inOrder(next: SocketHandlers, inflate: Inflate, onBroken: () => void): SocketHandlers {
  /** `run` is null while the frame is being expanded. */
  const waiting: Array<{ run: (() => void) | null }> = [];
  const pass = (run: () => void): void => {
    if (waiting.length === 0) run();
    else waiting.push({ run });
  };
  const settle = (): void => {
    while (waiting.length > 0) {
      const { run } = waiting[0];
      if (run === null) return;
      waiting.shift();
      try {
        run();
      } catch (e) {
        // Reported like any error of an event handler. What waits behind it goes on.
        queueMicrotask(() => {
          throw e;
        });
      }
    }
  };
  return {
    onMessageBinary: (frame) => {
      const packed = splitDeflated(frame);
      if (packed === null) {
        pass(() => next.onMessageBinary(frame));
        return;
      }
      const entry: { run: (() => void) | null } = { run: null };
      waiting.push(entry);
      const { plain, payload, body } = packed;
      void inflate(body, payload).then(
        () => {
          entry.run = () => next.onMessageBinary(plain);
          settle();
        },
        () => {
          onBroken();
          entry.run = () => next.onMessageBinary(new Uint8Array(0));
          settle();
        },
      );
    },
    onMessageText: (text) => pass(() => next.onMessageText(text)),
    onClose: (code, reason) => pass(() => next.onClose(code, reason)),
  };
}
