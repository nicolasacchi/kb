// What the tests of the browser view share. All content is synthetic.
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import type { Wire } from "./viewSocket";

export function mkStatus(over: Partial<TermBrowserStatus> = {}): TermBrowserStatus {
  return {
    state: "agent",
    gone: null,
    setup: "ready",
    program: "Chromium 161",
    page: { n: 1, address: "https://shop.example/login", login: false },
    field: null,
    logins: "temporary",
    kept: false,
    person_since_unix: null,
    ...over,
  };
}

export function pictureBytes(o: { frame?: number; page?: number; w?: number; h?: number; kind?: number; body?: number[] }): ArrayBuffer {
  const body = o.body ?? [1, 2, 3];
  const buf = new ArrayBuffer(16 + body.length);
  const v = new DataView(buf);
  v.setUint8(0, 1);
  v.setUint8(1, o.kind ?? 1);
  v.setUint32(4, o.frame ?? 1);
  v.setUint32(8, o.page ?? 1);
  v.setUint16(12, o.w ?? 1200);
  v.setUint16(14, o.h ?? 900);
  new Uint8Array(buf, 16).set(body);
  return buf;
}

/** A socket that a test drives by hand. */
export class FakeWire implements Wire {
  binaryType = "";
  onopen: Wire["onopen"] = null;
  onmessage: Wire["onmessage"] = null;
  onclose: Wire["onclose"] = null;
  readonly sent: unknown[] = [];
  closed = false;
  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }
  close(): void {
    this.closed = true;
  }
  state(status: TermBrowserStatus, over: { view?: string; here?: boolean } = {}): void {
    this.onmessage?.({ data: JSON.stringify({ t: "state", view: over.view ?? "v7k2m9qa", here: over.here ?? false, status }) });
  }
  picture(o: Parameters<typeof pictureBytes>[0] = {}): void {
    this.onmessage?.({ data: pictureBytes(o) });
  }
}
