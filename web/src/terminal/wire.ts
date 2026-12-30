// T14 — the kb-term/1 client-side wire codec.
//
// Wire names are copied from the merged Rust contract
// (`crates/kb-term/src/wire.rs`, `PROTO = "kb-term/1"`) and pinned by the
// golden lock-step test (`wire.test.ts`), which reads T1's golden JSON
// files and fails if a golden gains a field outside `KNOWN_SERVER_KEYS`.
// Both directions were verified against that source:
//
//   * Server→client binary: 8-byte BIG-ENDIAN u64 offset of payload byte
//     0, then payload. Shorter than 8 bytes is a protocol error. Offsets
//     are JS-safe integers (`< 2^53`, matching the Rust `MAX_OFFSET`).
//     The viewer-id prefix the tap adds to S→C bodies is stripped by
//     kb-server (`strip_s2c_id`); the browser only ever sees this shape,
//     or, when it asked for it, a large frame compressed by kb-server
//     (`splitDeflated`).
//   * Server→client text: JSON `{"t": "<kind>", ...}` with unknown
//     fields tolerated on read (newer servers stay readable). Unknown
//     kinds are ignored by the session machine, never thrown.
//   * Client→server: JSON `{"t": "input", "data": "<string>"}`, plus the
//     bodiless `ping`, `park` and `unpark`, each only to a tap whose `hello`
//     said it knows them. Resume is the `?from=` query parameter on the
//     WebSocket URL, not a frame; the client never sends `resumefrom` or
//     `takesize` frames.

export const PROTO = "kb-term/1";

/** Largest legal stream offset (offsets are JS-safe integers, `< 2^53`). */
export const MAX_OFFSET: number = 2 ** 53;

export class WireProtocolError extends Error {
  readonly kind: "short-binary" | "offset-out-of-range" | "malformed-text";
  constructor(kind: "short-binary" | "offset-out-of-range" | "malformed-text", detail: string) {
    super(`${kind}: ${detail}`);
    this.name = "WireProtocolError";
    this.kind = kind;
  }
}

// ---------------------------------------------------------- binary frames

export interface DecodedBinaryFrame {
  offset: number;
  payload: Uint8Array;
}

/** Decode one binary frame: 8-byte BE u64 offset + payload. */
export function decodeBinaryFrame(frame: ArrayBuffer | Uint8Array): DecodedBinaryFrame {
  const bytes = frame instanceof Uint8Array ? frame : new Uint8Array(frame);
  if (bytes.byteLength < 8) {
    throw new WireProtocolError("short-binary", `frame is ${bytes.byteLength} bytes, need >= 8`);
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const offsetBig = view.getBigUint64(0, false);
  if (offsetBig > BigInt(Number.MAX_SAFE_INTEGER)) {
    throw new WireProtocolError("offset-out-of-range", `offset ${offsetBig.toString()} >= 2^53`);
  }
  return { offset: Number(offsetBig), payload: bytes.subarray(8) };
}

/** Longest payload a compressed frame may declare: the tap's own frame limit. */
const MAX_INFLATED = 1024 * 1024 + 512;

/** A compressed binary frame, taken apart. */
export interface DeflatedFrame {
  /** Room for the plain frame: its header is written, the payload is still to come. */
  plain: Uint8Array;
  /** The payload part of `plain`. */
  payload: Uint8Array;
  /** The raw deflate data. */
  body: Uint8Array;
}

/**
 * Take a frame that kb-server compressed apart: the 8-byte offset with its top
 * bit set, the length of the payload (u32, big-endian), then the payload as raw
 * deflate. An offset never has that bit, so any other frame gives null. So does
 * a length no frame can have: read as a plain frame it is a protocol error.
 */
export function splitDeflated(frame: Uint8Array): DeflatedFrame | null {
  if (frame.length < 12 || (frame[0] & 0x80) === 0) return null;
  const size = new DataView(frame.buffer, frame.byteOffset, frame.byteLength).getUint32(8, false);
  if (size > MAX_INFLATED) return null;
  const plain = new Uint8Array(8 + size);
  plain.set(frame.subarray(0, 8));
  plain[0] &= 0x7f;
  return { plain, payload: plain.subarray(8), body: frame.subarray(12) };
}

/** Encode one binary frame (used by tests and the e2e fake tap). */
export function encodeBinaryFrame(offset: number, payload: Uint8Array): Uint8Array {
  if (!Number.isSafeInteger(offset) || offset < 0) {
    throw new WireProtocolError("offset-out-of-range", `offset ${offset} is not a safe integer`);
  }
  const out = new Uint8Array(8 + payload.length);
  new DataView(out.buffer).setBigUint64(0, BigInt(offset), false);
  out.set(payload, 8);
  return out;
}

// ------------------------------------------------------------ text frames

export interface HelloFrame {
  t: "hello"; proto: string; session: string; epoch: string; harness: string; bound_sid: string | null;
  /** The viewer id this socket joined the tap under (T18). Absent from an older tap. */
  viewer?: string;
  /** The tap answers a client `ping` with `{t:"pong"}` (FUTERMLIVE). Absent from an older tap. */
  pong?: boolean;
  /** The tap stops sending to a viewer that asks it to (`park`), until `unpark`. Absent from an older tap. */
  park?: boolean;
}
export interface ProfileFrame {
  t: "profile"; xterm: string; serialize: string; width: string; image: string;
  cols: number; rows: number; scrollback: number; scroll_on_erase_in_display: boolean;
  cell_px_w: number; cell_px_h: number; theme: unknown;
}
export interface ImageDefFrame {
  t: "imagedef"; seq: number; id: number; gen: number; sha256: string; mime: string;
  w: number; h: number; cols: number; rows: number; offset: number;
}
export interface SeedFrame {
  t: "seed"; offset: number; len: number;
  /** The newest marker this seed already covers. Absent from an older tap. */
  mseq?: number;
  /** Older history exists that this seed does not carry (the answer to an `unpark` that missed much). */
  partial?: boolean;
}
export interface ResizeFrame { t: "resize"; seq: number; offset: number; cols: number; rows: number }
export interface SizechangedFrame { t: "sizechanged"; seq: number; cols: number; rows: number; by: string; offset: number }
export interface GfxresetFrame { t: "gfxreset"; seq: number; gen: number; offset: number }
export interface ExitFrame { t: "exit"; seq: number; code: number | null; offset: number }
export interface ClipboardFrame { t: "clipboard"; offset: number; data_b64: string }
export interface ErrorFrame { t: "error"; code: string; msg: string }
export interface PongFrame { t: "pong" }
export interface UnknownFrame { t: "unknown"; raw: string }

export type ServerTextFrame =
  | HelloFrame | ProfileFrame | ImageDefFrame | SeedFrame | ResizeFrame
  | SizechangedFrame | GfxresetFrame | ExitFrame | ClipboardFrame | ErrorFrame | PongFrame | UnknownFrame;

/**
 * Parse one server→client text frame. Malformed JSON or a missing string
 * `t` is a protocol error; an unknown kind yields `{t: "unknown"}` and is
 * ignored by the session machine (never thrown).
 */
export function parseTextFrame(raw: string): ServerTextFrame {
  let obj: unknown;
  try {
    obj = JSON.parse(raw);
  } catch {
    throw new WireProtocolError("malformed-text", "frame is not JSON");
  }
  if (typeof obj !== "object" || obj === null) {
    throw new WireProtocolError("malformed-text", "frame is not an object");
  }
  // Narrow the `t` discriminant before naming the shape (no inline-cast
  // member access): `t` is a string here, so the switch below dispatches
  // on a checked value and the cast only renames the object.
  if (!("t" in obj) || typeof obj.t !== "string") {
    throw new WireProtocolError("malformed-text", "frame has no string `t`");
  }
  switch (obj.t) {
    case "hello": return obj as unknown as HelloFrame;
    case "profile": return obj as unknown as ProfileFrame;
    case "imagedef": return obj as unknown as ImageDefFrame;
    case "seed": return obj as unknown as SeedFrame;
    case "resize": return obj as unknown as ResizeFrame;
    case "sizechanged": return obj as unknown as SizechangedFrame;
    case "gfxreset": return obj as unknown as GfxresetFrame;
    case "exit": return obj as unknown as ExitFrame;
    case "clipboard": return obj as unknown as ClipboardFrame;
    case "error": return obj as unknown as ErrorFrame;
    case "pong": return obj as unknown as PongFrame;
    default: return { t: "unknown", raw };
  }
}

// ------------------------------------------------------------ known keys
//
// The lock-step test asserts every golden's key set is contained in the
// entry for its kind, so a new golden field fails the test until this
// table is extended alongside the TS type.

export const KNOWN_SERVER_KEYS: Record<string, readonly string[]> = {
  hello: ["t", "proto", "session", "epoch", "harness", "bound_sid", "viewer", "pong", "park"],
  profile: ["t", "xterm", "serialize", "width", "image", "cols", "rows", "scrollback", "scroll_on_erase_in_display", "cell_px_w", "cell_px_h", "theme"],
  imagedef: ["t", "seq", "id", "gen", "sha256", "mime", "w", "h", "cols", "rows", "offset"],
  seed: ["t", "offset", "len", "mseq", "partial"],
  resize: ["t", "seq", "offset", "cols", "rows"],
  sizechanged: ["t", "seq", "cols", "rows", "by", "offset"],
  gfxreset: ["t", "seq", "gen", "offset"],
  exit: ["t", "seq", "code", "offset"],
  clipboard: ["t", "offset", "data_b64"],
  error: ["t", "code", "msg"],
  pong: ["t"],
};

export const KNOWN_CLIENT_KEYS: Record<string, readonly string[]> = {
  input: ["t", "data"],
  resumefrom: ["t", "offset", "mseq", "epoch"],
  ping: ["t"],
  park: ["t"],
  unpark: ["t"],
  takesize: ["t", "cols", "rows"],
};

// ------------------------------------------------------------- client out

export interface InputFrame { t: "input"; data: string }

/** Encode keystrokes as `{"t":"input","data":"..."}` (field order pinned). */
export function encodeInput(data: string): string {
  const frame: InputFrame = { t: "input", data };
  return JSON.stringify(frame);
}

/**
 * Most UTF-16 units in one input frame. JSON escapes a unit to 6 bytes at most, so a frame stays below the
 * 64 KiB above which the relay drops it without a word.
 */
export const INPUT_PIECE_MAX = 8192;

const PASTE_END = "\x1b[201~";

/** One half of a surrogate pair stands at `i`: the first (0xd800) or the second (0xdc00). */
const isHalf = (s: string, i: number, half: 0xd800 | 0xdc00): boolean => (s.charCodeAt(i) & 0xfc00) === half;

/**
 * What the reader typed or pasted, as the texts of the frames it goes out in: joined they are `data` again, and a
 * short input is one. A cut never goes through a surrogate pair or the mark that closes a bracketed paste. Nor does
 * it stand right behind a line break: the server reads each frame by itself, and one that ends so is an Enter to it.
 */
export function inputPieces(data: string): string[] {
  const out: string[] = [];
  let at = 0;
  while (data.length - at > INPUT_PIECE_MAX) {
    let end = at + INPUT_PIECE_MAX;
    // Any whole mark in these ten units has the cut inside it.
    const from = end - PASTE_END.length + 1;
    const mark = data.slice(from, end + PASTE_END.length - 1).indexOf(PASTE_END);
    if (mark >= 0) end = from + mark;
    if (isHalf(data, end - 1, 0xd800) && isHalf(data, end, 0xdc00)) end -= 1;
    let before = end;
    while (before > at && data[before - 1] === "\r") before -= 1;
    // Nothing but line breaks: they go as they are.
    if (before > at) end = before;
    out.push(data.slice(at, end));
    at = end;
  }
  out.push(data.slice(at));
  return out;
}

/**
 * Encode xterm `onBinary` bytes as an input frame. xterm binary payloads
 * are UTF-8 key sequences (kitty keys with Unicode); decode them and use
 * the pinned string frame. (Previously the Uint8Array reached
 * `encodeInput`'s `JSON.stringify` directly, emitting a number-keyed
 * object the relay cannot decode.)
 */
export function encodeBinaryInput(data: Uint8Array): string {
  const text = new TextDecoder("utf-8").decode(data);
  return encodeInput(text);
}

/** Encode the liveness probe: `{"t":"ping"}` (the cframe_ping golden). */
export function encodePing(): string {
  return JSON.stringify({ t: "ping" });
}

/** Stop sending to this viewer: nobody looks at it. Only to a tap whose `hello` said `park`. */
export function encodePark(): string {
  return JSON.stringify({ t: "park" });
}

/** Start sending again: what was missed, or the current screen. */
export function encodeUnpark(): string {
  return JSON.stringify({ t: "unpark" });
}
