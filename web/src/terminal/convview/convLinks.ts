// Conversation view: turn plain text into segments (text / url / file / commit / artifact /
// dispatch / session). Pure and total: never throws, segments concatenate back to the input byte
// for byte. Rules, in order: http(s) URLs, files the session itself touched (its file list),
// dispatch act ids and session UUIDs, commits the session itself made (its commit list). There is
// no artifact id or title scanning, and shell arguments are never scanned except through the same
// rules. A file or commit chip OPENS the kb-code reader only through the injected
// `CodeReaderResolver` (built from the operator-declared `[kb.*] code_repos` map, see
// codeReaderRoots.ts); a repo is never guessed from a path, a cwd or a basename, and a miss stays
// a copy chip that says why.
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { commitHref } from "../../api/sessionCard";
import { artifactHref } from "../../lib/artifactHref";
import { codeReaderUrl } from "../../lib/codeLensUrl";
import { boardHref } from "../../lib/dispatchBoard";
import { findUrls } from "../links";

export type SegmentType = "text" | "url" | "file" | "commit" | "artifact" | "dispatch" | "session";

export interface Segment {
  t: SegmentType;
  /** The verbatim source slice: segments always concatenate back to the input. */
  text: string;
  href?: string;
  hint?: string;
  /** Why a file or commit chip is copy-only (shown in its title). */
  why?: string;
  /** An in-app path (router navigation), for the dispatch and session kinds. */
  go?: string;
}

/** Only these hrefs are ever rendered as a link: http(s) or site-relative. */
export function safeHref(href: string | undefined): string | null {
  if (!href) return null;
  return /^https?:\/\//i.test(href) || /^\/(?!\/)/.test(href) ? href : null;
}

/**
 * An OPTIONAL injected resolver from a session file path or commit to a kb-code repo. Production
 * builds it from the declared `code_repos` map (codeReaderRoots.ts); absent, every chip is a copy
 * chip. It never guesses.
 */
export interface CodeReaderResolver {
  codeUrl: string;
  /** `ref`: the branch whose committed text it is; absent = the file as it is on disk. */
  repoFor(path: string): { repo: string; rel: string; ref?: string } | null;
  /** The kb-code repo of a commit (by its full sha), or null; absent = commit chips only copy. */
  commitRepo?(fullSha: string): string | null;
  /** Why `repoFor(path)` missed, for the copy chip's title. */
  missReason?(path: string): string | undefined;
  /** Why `commitRepo(fullSha)` missed when something more specific than "not declared" is known. */
  commitMissReason?(fullSha: string): string | undefined;
}

export interface LinkCtx {
  /** Keyed by the file's verbatim path. Treat as immutable once passed in. */
  files: Map<string, SessionFileOut>;
  /** Known commit shas (7 to 40 hex chars; prefix matching covers both). */
  commits: Set<string>;
  commitSubjects: Map<string, string>;
  /** Absent when no declared repo map applies: file and commit chips then stay copy chips. */
  codeReader?: CodeReaderResolver;
  /** Why there is no `codeReader` (shown instead of the default sentence in a copy chip's title). */
  noReaderReason?: string;
  /** The dispatch board is linked to only when it is enabled. */
  dispatch?: { enabled: boolean };
  /** This conversation's own session id (its own UUID stays plain text; the board filter uses it). */
  sid?: string;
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

/** The start line of a `:N` / `:a-b` suffix on a file token, else undefined. */
function lineOf(tok: string): number | undefined {
  const m = /:(\d+)(?:-\d+)?$/.exec(tok);
  if (!m) return undefined;
  const n = Number(m[1]);
  return n > 0 ? n : undefined;
}

export const MISS_NO_COMMIT_REPO = "This commit's repo root is not declared in code_repos";

export const NO_CODE_READER = "No code reader is known for this file";

function fileSegment(text: string, f: SessionFileOut, ctx?: LinkCtx): Segment {
  if (f.in_corpus && f.kb && f.source_relative) {
    const seg: Segment = { t: "artifact", text, href: artifactHref(f.kb, f.source_relative) };
    const hint = f.title ?? f.path;
    if (hint) seg.hint = hint;
    return seg;
  }
  const seg: Segment = { t: "file", text, hint: f.path };
  const reader = ctx?.codeReader;
  const hit = reader?.repoFor(f.path);
  if (reader && hit) {
    const href = safeHref(codeReaderUrl(reader.codeUrl, hit.repo, hit.rel, lineOf(text), hit.ref));
    if (href) {
      seg.href = href;
      if (hit.ref !== undefined) seg.hint = `${f.path}, as committed on ${hit.ref}`;
      return seg;
    }
  }
  const why = (reader && !hit ? reader.missReason?.(f.path) : undefined) ?? ctx?.noReaderReason;
  if (why) seg.why = why;
  return seg;
}

/**
 * A `ToolCall.path_for_link`, used verbatim (never tokenized): an exact lookup,
 * then a unique boundary-suffix match. No match is a plain text segment; empty
 * input is null.
 */
export function linkPath(path: string, ctx: LinkCtx): Segment | null {
  if (!path) return null;
  const f = resolveFile(path, ctx);
  return f ? fileSegment(path, f, ctx) : { t: "text", text: path };
}

// --- scanning ---------------------------------------------------------------

const MASK = "\u0000";
// A path run, then an optional :line or :a-b suffix that is not glued to a word.
const FILE_TOKEN = /[\p{L}\p{N}_\-./@+~]+(?::\d+(?:-\d+)?(?![\p{L}\p{N}_]))?/gu;
const HEX = "[0-9a-f]";
const EDGE_BEFORE = "(?<![\\p{L}\\p{N}_-])";
const EDGE_AFTER = "(?![\\p{L}\\p{N}_-])";
/** `d-<digits>`, word-boundary anchored (never inside a longer word, id or dashed run). */
export const DISPATCH_TOKEN = new RegExp(`${EDGE_BEFORE}d-\\d+${EDGE_AFTER}`, "gu");
/** A canonical 8-4-4-4-12 hex UUID, any case, never a prefix of a longer run. */
export const UUID_TOKEN = new RegExp(
  `${EDGE_BEFORE}${HEX}{8}-${HEX}{4}-${HEX}{4}-${HEX}{4}-${HEX}{12}${EDGE_AFTER}`,
  "giu",
);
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
    out.push({ start, end: start + tok.length, seg: fileSegment(tok, f, ctx) });
  }
  return out;
}

const whole = (re: RegExp, text: string): boolean => {
  const m = new RegExp(re.source, re.flags.replace("g", "")).exec(text);
  return m !== null && m[0] === text;
};

/** A dispatch act id as a segment, or null (disabled, no session, or not a whole `d-N`). */
export function resolveDispatch(text: string, ctx: LinkCtx): Segment | null {
  if (!ctx.dispatch?.enabled || !ctx.sid || !whole(DISPATCH_TOKEN, text)) return null;
  return {
    t: "dispatch",
    text,
    go: boardHref({ session: ctx.sid, act: text }),
    hint: `Open ${text} on this session's dispatch board`,
  };
}

/** A full session UUID as a segment, or null (not a whole UUID, or this conversation's own id). */
export function resolveSessionId(text: string, ctx: LinkCtx): Segment | null {
  if (!whole(UUID_TOKEN, text)) return null;
  if (ctx.sid && ctx.sid.toLowerCase() === text.toLowerCase()) return null;
  return { t: "session", text, go: `/sessions/${text}`, hint: "Open this session" };
}

function idSpans(masked: string, ctx: LinkCtx): Span[] {
  const out: Span[] = [];
  const add = (re: RegExp, resolve: (t: string, c: LinkCtx) => Segment | null): void => {
    for (const m of masked.matchAll(re)) {
      const seg = resolve(m[0], ctx);
      if (seg) out.push({ start: m.index!, end: m.index! + m[0].length, seg });
    }
  };
  add(DISPATCH_TOKEN, resolveDispatch);
  add(UUID_TOKEN, resolveSessionId);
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
    const reader = ctx.codeReader;
    const repo = reader?.commitRepo?.(longest) ?? null;
    const href = reader && repo ? safeHref(commitHref(reader.codeUrl, repo, longest)) : null;
    if (href) seg.href = href;
    else if (reader?.commitRepo) seg.why = reader.commitMissReason?.(longest) ?? MISS_NO_COMMIT_REPO;
    else if (ctx.noReaderReason) seg.why = ctx.noReaderReason;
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
 * Rules in order: URLs (http/https), known files, dispatch ids and session UUIDs, known commits. Matches are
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
    const ids = idSpans(masked, ctx);
    masked = mask(masked, ids.sort((a, b) => a.start - b.start));
    const commits = commitSpans(masked, ctx);
    const spans = [...urlSpans, ...files, ...ids, ...commits].sort((a, b) => a.start - b.start);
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
