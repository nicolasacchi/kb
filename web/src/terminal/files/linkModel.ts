// FILELINK — pure helpers for the Files tab's "Add link or text": no React and
// no network. A pasted URL is only ever TEXT; nothing here resolves or fetches it.

export const NAME_MAX = 200;
const HOST_MAX = 48;

/** The trimmed content when it is exactly one http(s) URL, else null. */
export function singleUrl(content: string): URL | null {
  const t = content.trim();
  if (t === "" || /[\r\n]/.test(t)) return null;
  try {
    const u = new URL(t);
    return u.protocol === "http:" || u.protocol === "https:" ? u : null;
  } catch {
    return null;
  }
}

export const isSingleUrl = (content: string): boolean => singleUrl(content) !== null;

const pad = (n: number): string => String(n).padStart(2, "0");

/** `link-<host>.url.txt` for one http(s) URL, else `note-<YYYY-MM-DD>.txt` (local date). */
export function defaultName(content: string, now: Date = new Date()): string {
  const u = singleUrl(content);
  if (u) {
    const host = u.hostname.toLowerCase().replace(/[^a-z0-9.-]/g, "-").slice(0, HOST_MAX);
    return host === "" ? "link.url.txt" : `link-${host}.url.txt`;
  }
  return `note-${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}.txt`;
}

/** The name sent on save: trimmed, no separators or control characters, `.txt` when it has no extension. */
export function normaliseName(raw: string, fallback: string): string {
  // eslint-disable-next-line no-control-regex
  let n = raw.replace(/[\u0000-\u001f\u007f-\u009f]/g, "").replace(/[/\\]/g, "").trim();
  if (n === "" || n === "." || n === "..") n = fallback;
  if (!/\.[A-Za-z0-9]+$/.test(n)) n = `${n}.txt`;
  if (n.length > NAME_MAX) {
    const m = /\.[A-Za-z0-9]+$/.exec(n);
    const ext = m ? m[0] : "";
    n = n.slice(0, NAME_MAX - ext.length) + ext;
  }
  return n;
}

/** UTF-8 byte length. */
export function byteLength(s: string): number {
  return new TextEncoder().encode(s).length;
}

/** The text to store: a lone URL gets one trailing newline, anything else is verbatim. */
export function payloadOf(content: string): string {
  const u = singleUrl(content);
  return u ? `${content.trim()}\n` : content;
}
