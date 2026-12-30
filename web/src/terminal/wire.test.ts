// T14 — the golden lock-step test: every T1 golden JSON (under
// `crates/kb-term/tests/golden/`, read via the `getBuiltinModule` fs
// pattern) must parse into the typed union and its key set must stay
// inside `KNOWN_SERVER_KEYS`, so a new golden field fails here until
// the TS type is extended. Client-sent frames re-encode byte-identically.

import { describe, expect, it } from "vitest";

// Node's fs without Node typings (same trick as lib/codeDoors.runtime.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(dir: string): string[];
};
const here = (rel: string): string =>
  decodeURIComponent(new URL(rel, import.meta.url).pathname);
const GOLDEN_DIR = here("../../../crates/kb-term/tests/golden/");

import {
  decodeBinaryFrame,
  encodeBinaryFrame,
  encodeBinaryInput,
  encodeInput,
  encodePark,
  encodePing,
  encodeUnpark,
  INPUT_PIECE_MAX,
  inputPieces,
  KNOWN_CLIENT_KEYS,
  KNOWN_SERVER_KEYS,
  MAX_OFFSET,
  parseTextFrame,
  WireProtocolError,
} from "./wire";

function goldenNames(prefix: string): string[] {
  return fs
    .readdirSync(GOLDEN_DIR)
    .filter((n) => n.startsWith(prefix) && n.endsWith(".json"))
    .sort();
}

function readGolden(name: string): string {
  return fs.readFileSync(GOLDEN_DIR + name, "utf8");
}

describe("binary frames", () => {
  it("MAX_OFFSET is exactly 2^53 (a 32-bit shift would give 2097152)", () => {
    expect(MAX_OFFSET).toBe(9007199254740992);
    expect(MAX_OFFSET).toBe(Number.MAX_SAFE_INTEGER + 1);
  });

  it("decodes offsets 0, 2^32+5 and near 2^53", () => {
    const payload = new TextEncoder().encode("hi");
    for (const offset of [0, 2 ** 32 + 5, Number.MAX_SAFE_INTEGER]) {
      const frame = encodeBinaryFrame(offset, payload);
      const decoded = decodeBinaryFrame(frame);
      expect(decoded.offset).toBe(offset);
      expect(Array.from(decoded.payload)).toEqual(Array.from(payload));
    }
  });

  it("round-trips offset+payload byte-identically through encode/decode", () => {
    const payload = new Uint8Array([1, 2, 3, 250]);
    const frame = encodeBinaryFrame(987654321, payload);
    expect(Array.from(frame.subarray(0, 8))).toEqual([
      0, 0, 0, 0, 58, 222, 104, 177,
    ]);
    const decoded = decodeBinaryFrame(frame);
    expect(decoded.offset).toBe(987654321);
    expect(Array.from(encodeBinaryFrame(decoded.offset, decoded.payload))).toEqual(
      Array.from(frame),
    );
  });

  it("treats frames shorter than 8 bytes as a protocol error", () => {
    for (const len of [0, 1, 7]) {
      expect(() => decodeBinaryFrame(new Uint8Array(len))).toThrow(WireProtocolError);
    }
  });

  it("rejects offsets >= 2^53", () => {
    const frame = new Uint8Array(8);
    new DataView(frame.buffer).setBigUint64(0, 1n << 53n, false);
    expect(() => decodeBinaryFrame(frame)).toThrow(WireProtocolError);
    const tooBig = new Uint8Array(8);
    new DataView(tooBig.buffer).setBigUint64(0, (1n << 64n) - 1n, false);
    expect(() => decodeBinaryFrame(tooBig)).toThrow(WireProtocolError);
  });
});

describe("server text frames (goldens)", () => {
  it("parses every sframe_* golden into the typed union and unknown t is ignored", () => {
    const names = goldenNames("sframe_");
    expect(names.length).toBeGreaterThan(0);
    for (const name of names) {
      const raw = readGolden(name);
      const parsed = parseTextFrame(raw);
      expect(parsed.t, name).not.toBe("unknown");
      const golden = JSON.parse(raw) as Record<string, unknown>;
      const kind = golden.t as string;
      expect(KNOWN_SERVER_KEYS[kind], name).toBeDefined();
      const goldenKeys = Object.keys(golden).sort();
      const knownKeys = [...KNOWN_SERVER_KEYS[kind]].sort();
      // Every golden key must be known to the TS type (the lock-step).
      for (const k of goldenKeys) expect(knownKeys, `${name} key ${k}`).toContain(k);
      // Spot-check the discriminant round-trip field.
      expect(parsed.t, name).toBe(kind);
      // Client-sent re-encode (input) is covered below; for server frames
      // the typed view must hold the golden's fields.
    }
  });

  it("marks an unknown kind as unknown (ignored, never thrown)", () => {
    expect(parseTextFrame('{"t":"totally-new","x":1}')).toEqual({
      t: "unknown",
      raw: '{"t":"totally-new","x":1}',
    });
  });

  it("throws on malformed text", () => {
    expect(() => parseTextFrame("not json")).toThrow(WireProtocolError);
    expect(() => parseTextFrame('{"kind":"x"}')).toThrow(WireProtocolError);
  });

  it("tolerates unknown fields on a known kind (newer servers stay readable)", () => {
    const frame = parseTextFrame(
      '{"t":"profile","xterm":"6.0.0","serialize":"0.14.0","width":"w","image":"0.9.0","cols":120,"rows":40,"scrollback":50000,"scroll_on_erase_in_display":true,"cell_px_w":9,"cell_px_h":18,"theme":null,"future_field":7}',
    );
    expect(frame.t).toBe("profile");
  });
});

describe("client text frames (goldens)", () => {
  it("re-encodes every client-sent golden byte-identically", () => {
    // The only frame this unit sends is `input`; the others pin their key
    // sets for the lock-step.
    const raw = readGolden("cframe_input.json").trim();
    expect(encodeInput("hello")).toBe(raw);
    for (const name of goldenNames("cframe_")) {
      const golden = JSON.parse(readGolden(name)) as Record<string, unknown>;
      const kind = golden.t as string;
      expect(KNOWN_CLIENT_KEYS[kind], name).toBeDefined();
      for (const k of Object.keys(golden)) {
        expect([...KNOWN_CLIENT_KEYS[kind]].sort(), `${name} key ${k}`).toContain(k);
      }
    }
  });

  it("encodeInput escapes the data string exactly as JSON", () => {
    expect(encodeInput("a\"b\nc")).toBe('{"t":"input","data":"a\\"b\\nc"}');
    expect(encodeInput("")).toBe('{"t":"input","data":""}');
  });
  it("encodeBinaryInput decodes UTF-8 bytes into the pinned string frame", () => {
    // Ctrl-Z (0x1A) and a UTF-8 multi-byte sequence must stay a string,
    // never a number-keyed object.
    expect(encodeBinaryInput(new Uint8Array([26]))).toBe('{"t":"input","data":"\\u001a"}');
    expect(encodeBinaryInput(new TextEncoder().encode("hé"))).toBe('{"t":"input","data":"hé"}');
    expect(encodeBinaryInput(new Uint8Array([]))).toBe('{"t":"input","data":""}');
    expect(encodeBinaryInput(new Uint8Array([26]))).not.toContain('"0":');
  });
});

describe("FUTERMLIVE pong / ping frames", () => {
  it("parses {t:'pong'} into the typed union and pins its key set", () => {
    expect(parseTextFrame('{"t":"pong"}')).toEqual({ t: "pong" });
    expect(KNOWN_SERVER_KEYS.pong).toEqual(["t"]);
  });

  it("hello may carry the pong capability bit", () => {
    expect(KNOWN_SERVER_KEYS.hello).toContain("pong");
    const f = parseTextFrame(
      '{"t":"hello","proto":"kb-term/1","session":"s","epoch":"e","harness":"omp","bound_sid":null,"pong":true}',
    );
    expect(f).toMatchObject({ t: "hello", pong: true });
  });

  it("encodePing is the cframe_ping golden byte-for-byte", () => {
    expect(encodePing()).toBe(readGolden("cframe_ping.json").trim());
  });
});


describe("park and unpark", () => {
  it("are bodiless frames, and the capability and the seed's new fields are known keys", () => {
    expect(encodePark()).toBe('{"t":"park"}');
    expect(encodeUnpark()).toBe('{"t":"unpark"}');
    expect(KNOWN_CLIENT_KEYS.park).toEqual(["t"]);
    expect(KNOWN_CLIENT_KEYS.unpark).toEqual(["t"]);
    expect(KNOWN_SERVER_KEYS.hello).toContain("park");
    expect(KNOWN_SERVER_KEYS.seed).toEqual(expect.arrayContaining(["mseq", "partial"]));
  });
});

describe("inputPieces", () => {
  const OPEN = "\x1b[200~";
  const CLOSE = "\x1b[201~";
  const bytes = (piece: string): number => new TextEncoder().encode(encodeInput(piece)).length;

  it("a short input is one piece, the empty one too", () => {
    for (const data of ["", "x", `${OPEN}a\rb${CLOSE}`, "a".repeat(INPUT_PIECE_MAX)]) expect(inputPieces(data)).toEqual([data]);
  });

  it("200 KB come back whole and in order, each frame below the relay's 64 KiB", () => {
    const lines = Array.from({ length: 5_000 }, (_, i) => `line ${i} ${"x".repeat(30)}`).join("\r");
    const data = `${OPEN}${lines}${CLOSE}`;
    expect(data.length).toBeGreaterThan(200_000);
    const pieces = inputPieces(data);
    expect(pieces.length).toBeGreaterThan(20);
    expect(pieces.join("")).toBe(data);
    expect(pieces[0].startsWith(OPEN)).toBe(true);
    expect(pieces.at(-1)!.endsWith(CLOSE)).toBe(true);
    for (const p of pieces) expect(p.length).toBeLessThanOrEqual(INPUT_PIECE_MAX);
  });

  it("also when JSON escapes every character", () => {
    for (const ch of ["\x01", '"', "\\", "\ud800", "\u20ac"]) {
      const data = ch.repeat(40_000);
      const pieces = inputPieces(data);
      expect(pieces.join("")).toBe(data);
      for (const p of pieces) expect(bytes(p)).toBeLessThan(64 * 1024);
    }
  });

  it("never cuts an emoji, wherever the cut would fall", () => {
    for (const lead of ["", "a"]) {
      const pieces = inputPieces(lead + "\u{1f600}".repeat(10_000));
      expect(pieces.length).toBeGreaterThan(2);
      for (const p of pieces) expect(p.replace(/\u{1f600}/gu, "")).toBe(p === pieces[0] ? lead : "");
    }
  });

  it("never cuts the closing mark, wherever the cut would fall", () => {
    for (let n = INPUT_PIECE_MAX - OPEN.length - 8; n <= INPUT_PIECE_MAX; n += 1) {
      const data = `${OPEN}${"a".repeat(n)}${CLOSE}`;
      const pieces = inputPieces(data);
      expect(pieces.join("")).toBe(data);
      expect(pieces.at(-1)!.endsWith(CLOSE), String(n)).toBe(true);
    }
  });

  it("a cut does not stand behind a line break, which would read as an Enter; only line breaks still go", () => {
    const pieces = inputPieces(`${"a".repeat(INPUT_PIECE_MAX - 2)}\r\rb`);
    expect(pieces).toEqual(["a".repeat(INPUT_PIECE_MAX - 2), "\r\rb"]);
    expect(inputPieces("\r".repeat(INPUT_PIECE_MAX + 5)).map((p) => p.length)).toEqual([INPUT_PIECE_MAX, 5]);
  });
});
