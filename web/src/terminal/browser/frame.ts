// One picture of the socket: 16 bytes, big-endian, then the JPEG (`crates/kb-term/src/wire/browser.rs`,
// `encode_browser_frame`).

const HEADER = 16;
export const JPEG = 1;

export interface Picture {
  kind: number;
  /** Its number, for `got`. */
  frame: number;
  /** The number of the page it shows. */
  page: number;
  /** The size of what it shows, in CSS pixels of that page. */
  cssW: number;
  cssH: number;
  bytes: Uint8Array<ArrayBuffer>;
}

/** Null for what is no picture of this version. */
export function readPicture(buf: ArrayBuffer): Picture | null {
  if (buf.byteLength <= HEADER) return null;
  const v = new DataView(buf);
  if (v.getUint8(0) !== 1) return null;
  const cssW = v.getUint16(12);
  const cssH = v.getUint16(14);
  if (cssW === 0 || cssH === 0) return null;
  return { kind: v.getUint8(1), frame: v.getUint32(4), page: v.getUint32(8), cssW, cssH, bytes: new Uint8Array(buf, HEADER) };
}
