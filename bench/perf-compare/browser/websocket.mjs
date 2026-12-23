// The server half of RFC 6455, as much of it as a terminal socket needs: text, binary, ping,
// close, no extensions (so what is counted is what is sent). A real socket and not Playwright's
// WebSocket mock, because the mock keeps every closed socket, and whatever the page had
// attached to it, alive for as long as the page lives.
import { createHash } from "node:crypto";

const GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const OP = { continuation: 0x0, text: 0x1, binary: 0x2, close: 0x8, ping: 0x9, pong: 0xa };

export const acceptKey = (key) => createHash("sha1").update(key + GUID).digest("base64");

/** One unmasked, unfragmented frame. */
export function encodeFrame(op, payload) {
  const n = payload.length;
  let head;
  if (n < 126) head = Buffer.from([0x80 | op, n]);
  else if (n < 65536) {
    head = Buffer.alloc(4);
    head[0] = 0x80 | op;
    head[1] = 126;
    head.writeUInt16BE(n, 2);
  } else {
    head = Buffer.alloc(10);
    head[0] = 0x80 | op;
    head[1] = 127;
    head.writeBigUInt64BE(BigInt(n), 2);
  }
  return Buffer.concat([head, payload]);
}

/** Takes the first whole frame off `buf`: `{ op, fin, payload, rest }`, or null when it is not all there. */
export function decodeFrame(buf) {
  if (buf.length < 2) return null;
  const fin = (buf[0] & 0x80) !== 0;
  const op = buf[0] & 0x0f;
  const masked = (buf[1] & 0x80) !== 0;
  let n = buf[1] & 0x7f;
  let at = 2;
  if (n === 126) {
    if (buf.length < 4) return null;
    n = buf.readUInt16BE(2);
    at = 4;
  } else if (n === 127) {
    if (buf.length < 10) return null;
    n = Number(buf.readBigUInt64BE(2));
    at = 10;
  }
  const mask = masked ? buf.subarray(at, at + 4) : null;
  if (masked) at += 4;
  if (buf.length < at + n) return null;
  const payload = Buffer.from(buf.subarray(at, at + n));
  if (mask) for (let i = 0; i < n; i += 1) payload[i] ^= mask[i & 3];
  return { op, fin, payload, rest: buf.subarray(at + n) };
}

/** Refuse an upgrade with a plain HTTP status. */
export function refuseUpgrade(raw, status, reason) {
  raw.end(`HTTP/1.1 ${status} ${reason}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n`);
}

/** The accepted socket of an HTTP `upgrade`. `onSent(bytes)` hears of every frame that leaves. */
export class ServerSocket {
  constructor(req, raw, head, { onText = () => {}, onClose = () => {}, onSent = () => {} } = {}) {
    this.raw = raw;
    this.open = true;
    this.onText = onText;
    this.onClose = onClose;
    this.onSent = onSent;
    this.pending = Buffer.alloc(0);
    this.parts = [];
    raw.setNoDelay(true);
    raw.write(
      "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n" +
        `Sec-WebSocket-Accept: ${acceptKey(req.headers["sec-websocket-key"] ?? "")}\r\n\r\n`,
    );
    raw.on("data", (chunk) => this.receive(chunk));
    raw.on("error", () => this.gone());
    raw.on("end", () => raw.end());
    raw.on("close", () => this.gone());
    if (head.length > 0) this.receive(head);
  }

  receive(chunk) {
    this.pending = this.pending.length === 0 ? chunk : Buffer.concat([this.pending, chunk]);
    for (;;) {
      const frame = decodeFrame(this.pending);
      if (frame === null) return;
      this.pending = frame.rest;
      if (frame.op === OP.close) {
        this.close(frame.payload.length >= 2 ? frame.payload.readUInt16BE(0) : 1000);
        return;
      }
      if (frame.op === OP.ping) this.send(OP.pong, frame.payload);
      else if (frame.op === OP.text || frame.op === OP.continuation) {
        this.parts.push(frame.payload);
        if (frame.fin) {
          const text = Buffer.concat(this.parts).toString("utf8");
          this.parts = [];
          this.onText(text);
        }
      }
    }
  }

  send(op, payload) {
    if (!this.open) return;
    const frame = encodeFrame(op, payload);
    this.onSent(frame.length);
    this.raw.write(frame);
  }
  text(value) {
    this.send(OP.text, Buffer.from(typeof value === "string" ? value : JSON.stringify(value), "utf8"));
  }
  binary(payload) {
    this.send(OP.binary, payload);
  }

  close(code = 1000) {
    if (!this.open) return;
    const payload = Buffer.alloc(2);
    payload.writeUInt16BE(code, 0);
    this.send(OP.close, payload);
    this.raw.end();
    this.gone();
  }

  gone() {
    if (!this.open) return;
    this.open = false;
    this.onClose();
  }
}
