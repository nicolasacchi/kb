// CVRICH1 - TeX math for the Conversation view: the small, always-loaded half.
//
// LAZY: KaTeX, its stylesheet and fonts, remark-math and rehype-katex live in `mdMathKit.ts`,
// which this module reaches ONLY through `import()`. Nothing here may import them statically
// (type-only imports are erased): `scripts/check-main-chunk.mjs` fails the build when a KaTeX
// chunk is in the shell's static graph. A consumer checks `hasMathCandidate`, calls
// `ensureMath()`, and re-renders on `subscribeMath` once `mathKit()` is there. Until then, and
// for good when the chunk cannot be fetched, an answer shows its TeX source as text.
//
// PROSE FIRST: a transcript is full of dollars that are not math (`$5 and $10`, `$HOME`). A
// single-dollar span becomes math only when it reads as TeX (`looksLikeTex`); every other span
// goes back to the text its author typed (`remarkMathGuard`). `\(..\)` and `\[..\]` are also
// Markdown's escaped brackets, so `normalizeMathDelims` rewrites them only around TeX.

import type { PluggableList, Plugin, Processor } from "unified";

export interface MathKit {
  remarkPlugins: PluggableList;
  rehypePlugins: PluggableList;
}

// ----- the candidate pre-check -----

const MATH_FENCE = /^(?:[ \t>]|(?:[-*+]|\d{1,9}[.)])[ \t])*(?:`{3,}|~{3,})[ \t]*math(?=\s|$)/im;

/** Cheap pre-check: `$`, `\(`, `\[` or a math fence present. */
export function hasMathCandidate(text: string): boolean {
  return text.includes("$") || text.includes("\\(") || text.includes("\\[") || MATH_FENCE.test(text);
}

// ----- the inline guard -----

const TEX_MAX_CHARS = 200;
/** A control word (`\alpha`) or one of the control symbols only TeX writes (`\\`, `\{`, `\,`). */
const TEX_COMMAND = /\\[A-Za-z\\{}|,;!]/;
const TEX_CHARS = /^[A-Za-z0-9\s+\-*/=<>()[\]{}^_.,|!:']+$/;
const MONEY = /^[\d.,]+$/;
const WORD_IDENT = /^[A-Za-z][A-Za-z0-9]*$/;
const ENV_IDENT = /^[A-Z][A-Z0-9_]*$/;
/** `x1`, `X_1`: one letter and a numeric subscript is a variable, never a word or an env name. */
const LETTER_INDEX = /^[A-Za-z]_?\d+$/;
const WORD_RUN = /[A-Za-z]{2,}/g;

/** The inline `$...$` guard: true only when the span reads as TeX rather than prose, money or shell. */
export function looksLikeTex(value: string): boolean {
  if (value === "" || value !== value.trim() || /[\r\n]/.test(value) || value.length > TEX_MAX_CHARS) return false;
  if (TEX_COMMAND.test(value)) return true;
  if (!TEX_CHARS.test(value)) return false;
  if (MONEY.test(value)) return false;
  if (value.length >= 2 && (WORD_IDENT.test(value) || ENV_IDENT.test(value)) && !LETTER_INDEX.test(value)) return false;
  // Words side by side read as prose (`ig, and on`); one word among symbols does not (`O(n log n)`).
  if ((value.match(WORD_RUN)?.length ?? 0) >= 2) return false;
  return true;
}

interface MdPoint {
  offset?: number;
}

/** The slice of an mdast node the guard reads and writes. */
interface MdNode {
  type: string;
  value?: string;
  children?: MdNode[];
  position?: { start: MdPoint; end: MdPoint };
}

/** The span as its author typed it and the char after it, when it sits on one line of a known source. */
function typedSpan(node: MdNode, src: string | null): { raw: string; next: string } | null {
  const from = node.position?.start.offset;
  const to = node.position?.end.offset;
  if (src === null || from === undefined || to === undefined) return null;
  const raw = src.slice(from, to);
  return raw.includes("\n") ? null : { raw, next: src.charAt(to) };
}

function spanIsTex(value: string, span: { raw: string; next: string } | null): boolean {
  if (!span) return looksLikeTex(value);
  // `$$ x $$` on one line is how display math is often written: its padding says nothing.
  if (span.raw.startsWith("$$")) return looksLikeTex(value.trim());
  // The tokenizer strips one pad space from each side, so `$ 5 and $ 10` is judged as typed;
  // and a closing dollar that runs into a digit is a price (`$5-$10`), the Pandoc rule.
  return !/\d/.test(span.next) && looksLikeTex(span.raw.slice(1, -1));
}

function dropPositions(node: MdNode): void {
  delete node.position;
  if (node.children) for (const kid of node.children) dropPositions(kid);
}

/**
 * The inline nodes of `text` with every dollar literal. A reverted span is prose, and prose
 * between two dollars may hold code spans, emphasis and links (`$5, run `x`, pay $10`): parsed
 * again they render as they did before math was read. Null when there is no parser or the
 * text is not one paragraph: the caller falls back to a plain text node.
 */
function reparse(proc: Processor, text: string): MdNode[] | null {
  if (!proc.parser) return null;
  // A dollar behind an odd backslash run is escaped already.
  const escaped = text.replace(/(\\*)\$/g, (all, slashes: string) => (slashes.length % 2 === 1 ? all : `${slashes}\\$`));
  const root: MdNode = proc.parse(escaped);
  const only = root.children?.length === 1 ? root.children[0] : undefined;
  if (!only || only.type !== "paragraph" || !only.children) return null;
  for (const kid of only.children) dropPositions(kid);
  return only.children;
}

/** Adjacent text nodes become one, so the find sees `costs $5 and $10` as one leaf again. */
function mergeText(kids: MdNode[]): void {
  for (let i = kids.length - 1; i > 0; i--) {
    const a = kids[i - 1];
    const b = kids[i];
    if (a.type === "text" && b.type === "text") {
      kids.splice(i - 1, 2, { type: "text", value: (a.value ?? "") + (b.value ?? "") });
    }
  }
}

function revertProse(parent: MdNode, src: string | null, proc: Processor): void {
  const kids = parent.children;
  if (!kids) return;
  let reverted = false;
  for (let i = 0; i < kids.length; i++) {
    const kid = kids[i];
    if (kid.type !== "inlineMath") {
      revertProse(kid, src, proc);
      continue;
    }
    const value = kid.value ?? "";
    const span = typedSpan(kid, src);
    if (spanIsTex(value, span)) continue;
    const text = span ? span.raw : `$${value}$`;
    const nodes = reparse(proc, text) ?? [{ type: "text", value: text }];
    kids.splice(i, 1, ...nodes);
    i += nodes.length - 1;
    reverted = true;
  }
  if (reverted) mergeText(kids);
}

/**
 * The unified plugin behind `looksLikeTex`: an `inlineMath` node that does not read as TeX goes
 * back to text with its dollars. Display `math` nodes are deliberate and are left alone.
 */
export const remarkMathGuard: Plugin<[]> = function () {
  const proc = this;
  return (tree, file) => {
    revertProse(tree, typeof file.value === "string" ? file.value : null, proc);
  };
};

// ----- `\(..\)` and `\[..\]` -----

const NL = 10;
const BACKSLASH = 92;
const BACKTICK = 96;

/** A fence opener at a line start, behind any indent, quote marker or list marker. */
const FENCE_OPEN = /(?:[ \t>]|(?:[-*+]|\d{1,9}[.)])[ \t])*(`{3,}|~{3,})([^\n]*)/y;

function runEnd(text: string, from: number, code: number): number {
  let i = from;
  while (i < text.length && text.charCodeAt(i) === code) i += 1;
  return i;
}

/** Is the line starting at `from` empty or whitespace (or the end of the text)? */
function blankLineAt(text: string, from: number): boolean {
  for (let i = from; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === NL) return true;
    if (c !== 32 && c !== 9 && c !== 13) return false;
  }
  return true;
}

/** The index just past the fenced block that opens on the line at `at`, or -1 when none opens there. */
function fencedEnd(text: string, at: number): number {
  FENCE_OPEN.lastIndex = at;
  const m = FENCE_OPEN.exec(text);
  if (!m) return -1;
  const run = m[1];
  // A backtick fence's info string holds no backtick: such a line opens a code span instead.
  if (run[0] === "`" && m[2].includes("`")) return -1;
  const closer = run[0] === "`" ? /^`+$/ : /^~+$/;
  let eol = text.indexOf("\n", at);
  while (eol !== -1) {
    const start = eol + 1;
    eol = text.indexOf("\n", start);
    const line = text.slice(start, eol === -1 ? text.length : eol).replace(/^[ \t>]+/, "").trimEnd();
    if (line.length >= run.length && closer.test(line)) return eol === -1 ? text.length : eol + 1;
  }
  // An unclosed fence runs to the end of the document.
  return text.length;
}

/** The index just past the code span whose opening run of `size` backticks ends at `from`, or -1. */
function codeSpanEnd(text: string, from: number, size: number): number {
  let i = from;
  while (i < text.length) {
    const c = text.charCodeAt(i);
    if (c === NL) {
      // A code span never leaves its paragraph.
      if (blankLineAt(text, i + 1)) return -1;
      i += 1;
    } else if (c === BACKTICK) {
      const end = runEnd(text, i, BACKTICK);
      if (end - i === size) return end;
      i = end;
    } else {
      i += 1;
    }
  }
  return -1;
}

/**
 * The index of the backslash of the closing `\)` / `\]` after `from`, or -1. A closer behind an
 * odd number of other backslashes is an escaped backslash and a bare bracket (`\\]` is a TeX
 * line break), not a delimiter. Inline math ends with its line, display math with its paragraph.
 */
function closerAt(text: string, from: number, bracket: string, multiline: boolean): number {
  for (let i = from; i < text.length; i++) {
    const c = text.charCodeAt(i);
    if (c === NL) {
      if (!multiline || blankLineAt(text, i + 1)) return -1;
      continue;
    }
    if (c !== BACKSLASH) continue;
    const end = runEnd(text, i, BACKSLASH);
    if ((end - i) % 2 === 1 && text[end] === bracket) return end - 1;
    i = end - 1;
  }
  return -1;
}

/** One rewrite: `text[from..to)` becomes `put`. */
interface Rewrite {
  from: number;
  to: number;
  put: string;
}

/** `\(x\)` at `open` as `$x$`. Null when it does not close on its line or does not read as TeX (`\(note\)`). */
function inlineRewrite(text: string, open: number, glued: boolean): Rewrite | null {
  if (glued) return null;
  const close = closerAt(text, open + 2, ")", false);
  if (close === -1) return null;
  const body = text.slice(open + 2, close).trim();
  // A dollar would end the `$` span early.
  if (body.includes("$") || !looksLikeTex(body)) return null;
  return { from: open, to: close + 2, put: `$${body}$` };
}

/**
 * `\[x\]` at `open` as a `$$` block of its own, set off by blank lines. The block keeps the
 * indent and quote markers of the opener's line, so display math inside a list item or a quote
 * stays inside it. A body on the opener's own line must read as TeX and be more than one char:
 * `see \[1\]` is a citation, `- \[x\]` a task marker, `arr\[i+1\]` (glued) an index.
 */
function displayRewrite(text: string, open: number, glued: boolean): Rewrite | null {
  const close = closerAt(text, open + 2, "]", true);
  if (close === -1) return null;
  const body = text.slice(open + 2, close);
  const head = text.slice(text.lastIndexOf("\n", open - 1) + 1, open);
  const prefix = head.match(/^[ \t>]*/)?.[0] ?? "";
  const quotes = prefix.split(">").length - 1;
  const lines = body.split("\n").map((raw, idx) => {
    let line = raw;
    for (let q = 0; idx > 0 && q < quotes; q++) {
      const rest = line.trimStart();
      if (!rest.startsWith(">")) break;
      line = rest.slice(1);
    }
    return line.trim();
  });
  while (lines.length > 0 && lines[0] === "") lines.shift();
  while (lines.length > 0 && lines[lines.length - 1] === "") lines.pop();
  // A line opening with `$$` would close the block early.
  if (lines.length === 0 || lines.some((l) => l.startsWith("$$"))) return null;
  if (!body.includes("\n") && (glued || lines[0].length < 2 || !looksLikeTex(lines[0]))) return null;

  const blank = prefix.trimEnd();
  // An opener that leads its line already left the prefix behind it: that line is the blank one.
  let put = head.length > prefix.length ? `\n${blank}\n` : "\n";
  put += `${prefix}$$\n`;
  for (const line of lines) put += `${prefix}${line}\n`;
  put += `${prefix}$$\n${blank}`;
  let to = close + 2;
  const eol = text.indexOf("\n", to);
  const rest = text.slice(to, eol === -1 ? text.length : eol);
  if (rest.trim() !== "") {
    put += `\n${prefix}`;
    to += rest.length - rest.trimStart().length;
  }
  return { from: open, to, put };
}

/** `\(x\)` -> `$x$` and `\[x\]` -> a `$$` block, outside fenced code and inline code. Identity when nothing matches. */
export function normalizeMathDelims(text: string): string {
  if (!text.includes("\\(") && !text.includes("\\[")) return text;
  let out = "";
  let copied = 0;
  let i = 0;
  let lineStart = true;
  while (i < text.length) {
    if (lineStart) {
      lineStart = false;
      const end = fencedEnd(text, i);
      if (end !== -1) {
        i = end;
        lineStart = true;
        continue;
      }
    }
    const c = text.charCodeAt(i);
    if (c === NL) {
      lineStart = true;
      i += 1;
      continue;
    }
    if (c === BACKTICK) {
      const open = runEnd(text, i, BACKTICK);
      const close = codeSpanEnd(text, open, open - i);
      i = close === -1 ? open : close;
      continue;
    }
    if (c !== BACKSLASH) {
      i += 1;
      continue;
    }
    const end = runEnd(text, i, BACKSLASH);
    // An even run is escaped backslashes only: what follows is not escaped, so not a delimiter.
    if ((end - i) % 2 === 0 || end >= text.length) {
      i = end;
      continue;
    }
    const escaped = text[end];
    // Right behind a word or a closing bracket the pair is Markdown's escape (`f\(x\)`, `m\[i\]\[j\]`).
    const glued = end - i === 1 && i > 0 && /[A-Za-z0-9)\]]/.test(text[i - 1]);
    const hit =
      escaped === "("
        ? inlineRewrite(text, end - 1, glued)
        : escaped === "["
          ? displayRewrite(text, end - 1, glued)
          : null;
    if (hit) {
      out += text.slice(copied, hit.from) + hit.put;
      copied = hit.to;
      i = hit.to;
      continue;
    }
    // Step over the escaped char too (an escaped backtick opens no code span); a newline starts a line.
    i = escaped === "\n" ? end : end + 1;
  }
  return copied === 0 ? text : out + text.slice(copied);
}

// ----- the lazy kit -----

/** A failed load (offline, a stale deploy) is retried on demand, at most this often. */
const RETRY_MS = 30_000;

type Loader = () => Promise<{ kit: MathKit }>;

const loadChunk: Loader = () => import("./mdMathKit");

let loader = loadChunk;
let kit: MathKit | null = null;
let loading = false;
let failedAt: number | null = null;
/** Moves on every load start and every seam call: a load that was overtaken never lands. */
let attempt = 0;
const listeners = new Set<() => void>();

function install(next: MathKit | null): void {
  if (next === kit) return;
  kit = next;
  for (const fn of [...listeners]) fn();
}

/** The loaded kit, or null until the lazy chunk has arrived. */
export function mathKit(): MathKit | null {
  return kit;
}

/** Start loading the kit once. Idempotent, never throws. */
export function ensureMath(): void {
  if (kit || loading) return;
  if (failedAt !== null && Date.now() - failedAt < RETRY_MS) return;
  loading = true;
  attempt += 1;
  const mine = attempt;
  loader().then(
    (chunk) => {
      if (mine !== attempt) return;
      loading = false;
      install(chunk.kit);
    },
    () => {
      if (mine !== attempt) return;
      loading = false;
      failedAt = Date.now();
    },
  );
}

/** useSyncExternalStore pair: the epoch is 0 until the kit is available, then 1. */
export function subscribeMath(onChange: () => void): () => void {
  listeners.add(onChange);
  return () => {
    listeners.delete(onChange);
  };
}

export function mathEpoch(): number {
  return kit ? 1 : 0;
}

/** Test seam: install or clear a kit synchronously (also moves the epoch and notifies subscribers). */
export function __setMathKit(next: MathKit | null): void {
  attempt += 1;
  loading = false;
  failedAt = null;
  install(next);
}

/** Test seam: stand in for the chunk import (null restores it). */
export function __setMathLoader(load: Loader | null): void {
  loader = load ?? loadChunk;
}
