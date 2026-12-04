// Conversation view: turn plain text into segments (text / url / file /
// commit / artifact). Pure and total: never throws, segments concatenate back
// to the input byte for byte. Only what the session itself touched can link:
// files from the session's file list, commits from its commit list. There is
// no artifact id or title scanning, and shell arguments are never scanned
// except through the same three rules.
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { artifactHref } from "../../lib/artifactHref";
import { findUrls } from "../links";

export type SegmentType = "text" | "url" | "file" | "commit" | "artifact";

export interface Segment {
  t: SegmentType;
  text: string;
  href?: string;
  hint?: string;
}

export interface LinkCtx {
  /** Keyed by the file's verbatim path. Treat as immutable once passed in. */
  files: Map<string, SessionFileOut>;
  /** Known commit shas (7 to 40 hex chars; prefix matching covers both). */
  commits: Set<string>;
  commitSubjects: Map<string, string>;
}

export const EMPTY_CTX: LinkCtx = {
  files: new Map(),
  commits: new Set(),
  commitSubjects: new Map(),
};

// --- indexes (built once per ctx collection, cached by identity) -----------

interface FileIndex {
  size: number;
  /** Every boundary suffix of every path -> the path, or null when ambiguous. */
  bySuffix: Map<string, string | null>;
}

const fileIndexes = new WeakMap<Map<string, SessionFileOut>, FileIndex>();

function fileIndex(files: Map<string, SessionFileOut>): FileIndex {
  const hit = fileIndexes.get(files);
  if (hit && hit.size === files.size) return hit;
  const bySuffix = new Map<string, string | null>();
  const add = (suffix: string, path: string): void => {
    if (!bySuffix.has(suffix)) bySuffix.set(suffix, path);
    else if (bySuffix.get(suffix) !== path) bySuffix.set(suffix, null);
  };
  for (const path of files.keys()) {
    add(path, path);
    // Suffixes that start right after a "/" (a path-segment boundary); never
    // one that starts with "/" itself.
    let i = path.indexOf("/");
    while (i !== -1) {
      if (i + 1 < path.length && path[i + 1] !== "/") add(path.slice(i + 1), path);
      i = path.indexOf("/", i + 1);
    }
  }
  const idx = { size: files.size, bySuffix };
  fileIndexes.set(files, idx);
  return idx;
}

interface CommitIndex {
  size: number;
  /** Lowercased sha by its first 7 chars. */
  byPrefix7: Map<string, string[]>;
}

const commitIndexes = new WeakMap<Set<string>, CommitIndex>();

function commitIndex(commits: Set<string>): CommitIndex {
  const hit = commitIndexes.get(commits);
  if (hit && hit.size === commits.size) return hit;
  const byPrefix7 = new Map<string, string[]>();
  for (const sha of commits) {
    const s = sha.toLowerCase();
    if (s.length < 7) continue;
    const k = s.slice(0, 7);
    const list = byPrefix7.get(k);
    if (!list) byPrefix7.set(k, [s]);
    else if (!list.includes(s)) list.push(s);
  }
  const idx = { size: commits.size, byPrefix7 };
  commitIndexes.set(commits, idx);
  return idx;
}

// --- resolution -------------------------------------------------------------

function resolveFile(key: string, ctx: LinkCtx): SessionFileOut | undefined {
  const exact = ctx.files.get(key);
  if (exact) return exact;
  const path = fileIndex(ctx.files).bySuffix.get(key);
  return path ? ctx.files.get(path) : undefined;
}

function fileSegment(text: string, f: SessionFileOut): Segment {
  if (f.in_corpus && f.kb && f.source_relative) {
    const seg: Segment = { t: "artifact", text, href: artifactHref(f.kb, f.source_relative) };
    const hint = f.title ?? f.path;
    if (hint) seg.hint = hint;
    return seg;
  }
  return { t: "file", text, hint: f.path };
}

/**
 * A `ToolCall.path_for_link`, used verbatim (never tokenized): an exact lookup,
 * then a unique boundary-suffix match. No match is a plain text segment; empty
 * input is null.
 */
export function linkPath(path: string, ctx: LinkCtx): Segment | null {
  if (!path) return null;
  const f = resolveFile(path, ctx);
  return f ? fileSegment(path, f) : { t: "text", text: path };
}

// --- scanning ---------------------------------------------------------------

const MASK = "\u0000";
// A path run, then an optional :line or :a-b suffix that is not glued to a word.
const FILE_TOKEN = /[\p{L}\p{N}_\-./@+~]+(?::\d+(?:-\d+)?(?![\p{L}\p{N}_]))?/gu;
const COMMIT_TOKEN = /(^|[^\p{L}\p{N}_])([0-9a-fA-F]{7,40})(?![\p{L}\p{N}_])/gu;

interface Span {
  start: number;
  end: number;
  seg: Segment;
}

function mask(text: string, spans: readonly Span[]): string {
  if (spans.length === 0) return text;
  let out = "";
  let at = 0;
  for (const s of spans) {
    out += text.slice(at, s.start) + MASK.repeat(s.end - s.start);
    at = s.end;
  }
  return out + text.slice(at);
}

function fileSpans(masked: string, ctx: LinkCtx): Span[] {
  const out: Span[] = [];
  if (ctx.files.size === 0) return out;
  for (const m of masked.matchAll(FILE_TOKEN)) {
    let tok = m[0];
    const colon = tok.search(/:\d/);
    let path = colon === -1 ? tok : tok.slice(0, colon);
    if (colon === -1) {
      path = path.replace(/\.+$/, "");
      tok = path;
    }
    if (!path || (!path.includes("/") && !path.includes("."))) continue;
    const f = resolveFile(path, ctx);
    if (!f) continue;
    const start = m.index!;
    out.push({ start, end: start + tok.length, seg: fileSegment(tok, f) });
  }
  return out;
}

function commitSpans(masked: string, ctx: LinkCtx): Span[] {
  const out: Span[] = [];
  if (ctx.commits.size === 0) return out;
  const idx = commitIndex(ctx.commits);
  for (const m of masked.matchAll(COMMIT_TOKEN)) {
    const tok = m[2]!;
    const cands = idx.byPrefix7.get(tok.slice(0, 7).toLowerCase());
    if (!cands) continue;
    const want = tok.toLowerCase();
    const hits = cands.filter((s) => s.startsWith(want));
    if (hits.length === 0) continue;
    // Abbreviated and full forms of one commit are the same commit; any other
    // pair sharing the prefix is ambiguous and stays plain text.
    const longest = hits.reduce((a, b) => (b.length > a.length ? b : a));
    if (!hits.every((h) => longest.startsWith(h))) continue;
    const start = m.index! + m[1]!.length;
    const seg: Segment = { t: "commit", text: tok };
    const subject = hits.map((h) => subjectFor(ctx, h)).find((x) => x);
    if (subject) seg.hint = subject;
    out.push({ start, end: start + tok.length, seg });
  }
  return out;
}

/** Subjects are keyed by whatever form the caller used; fall back to a case-insensitive scan. */
function subjectFor(ctx: LinkCtx, lower: string): string | undefined {
  const direct = ctx.commitSubjects.get(lower);
  if (direct) return direct;
  for (const sha of ctx.commits) if (sha.toLowerCase() === lower) return ctx.commitSubjects.get(sha);
  return undefined;
}

/**
 * Rules in order: URLs (http/https), known files, known commits. Matches are
 * non-overlapping; an earlier rule's span is masked from the later ones.
 */
export function linkify(text: string, ctx: LinkCtx): Segment[] {
  if (!text) return [];
  try {
    const urlSpans: Span[] = findUrls(text).map((u) => ({
      start: u.start,
      end: u.end,
      seg: { t: "url", text: text.slice(u.start, u.end), href: u.url },
    }));
    let masked = mask(text, urlSpans);
    const files = fileSpans(masked, ctx);
    masked = mask(masked, files);
    const commits = commitSpans(masked, ctx);
    const spans = [...urlSpans, ...files, ...commits].sort((a, b) => a.start - b.start);
    const out: Segment[] = [];
    let at = 0;
    for (const s of spans) {
      if (s.start < at) continue;
      if (s.start > at) out.push({ t: "text", text: text.slice(at, s.start) });
      out.push(s.seg);
      at = s.end;
    }
    if (at < text.length) out.push({ t: "text", text: text.slice(at) });
    return out;
  } catch {
    return [{ t: "text", text }];
  }
}
