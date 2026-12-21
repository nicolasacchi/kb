// CVRICH1 - omp's `:::` directive blocks, read by a pure line pre-pass ahead of the Markdown
// parser. The text between directives is handed on unchanged (`md` blocks hold the original lines
// byte for byte), so everything the Markdown renderer already does keeps working per segment.
//
// GRAMMAR: an opener is at most 3 spaces of indent, three or more colons, optional spaces or tabs
// and a known name (ASCII, any case) ending at the line end, whitespace or `[`; the trimmed rest of
// the line is the title (`:::tip[Title]` brackets stripped). A closer is at most 3 spaces, three or
// more colons and nothing but spaces or tabs: it closes the innermost open directive opened with
// exactly as many colons, else the innermost opened with fewer, with everything open inside it.
// An unknown name and an unmatched closer stay text. Lines inside a fenced code block are code.
// An unclosed directive runs to the end of what holds it (a streamed answer is often cut mid-block).
//
// LIMIT: directives are read at the top level and inside other directives, not inside a list or a
// block quote (a colon line indented four or more columns, or behind a `>`, stays Markdown text).

export type CalloutKind = "note" | "tip" | "important" | "warning" | "caution" | "insight";

export interface Pane {
  title: string;
  children: MdBlock[];
}

export type MdBlock =
  | { type: "md"; text: string }
  | { type: "details"; title: string; children: MdBlock[] }
  | { type: "callout"; kind: CalloutKind; title: string; children: MdBlock[] }
  | { type: "tabs"; panes: Pane[] }
  | { type: "columns"; panes: Pane[] }
  | { type: "cards"; panes: Pane[] }
  | { type: "steps" | "stats" | "tree"; title: string; children: MdBlock[] };

type GroupType = "tabs" | "columns" | "cards";

type Kind =
  | { type: "details" }
  | { type: "callout"; kind: CalloutKind }
  | { type: GroupType }
  | { type: "pane"; of: GroupType }
  | { type: "steps" | "stats" | "tree" };

// Maps, not object literals: the key is a word of the document, and `:::constructor` must not
// resolve through Object.prototype.
const CALLOUTS = new Map<string, CalloutKind>([
  ["note", "note"],
  ["info", "note"],
  ["tip", "tip"],
  ["hint", "tip"],
  ["important", "important"],
  ["warning", "warning"],
  ["warn", "warning"],
  ["caution", "caution"],
  ["danger", "caution"],
  ["error", "caution"],
  ["insight", "insight"],
]);

const NAMES = new Map<string, Kind>([
  ["details", { type: "details" }],
  ["fold", { type: "details" }],
  ["tabs", { type: "tabs" }],
  ["tab", { type: "pane", of: "tabs" }],
  ["columns", { type: "columns" }],
  ["column", { type: "pane", of: "columns" }],
  ["steps", { type: "steps" }],
  ["timeline", { type: "steps" }],
  ["stats", { type: "stats" }],
  ["metrics", { type: "stats" }],
  ["tree", { type: "tree" }],
  ["cards", { type: "cards" }],
  ["grid", { type: "cards" }],
  ["card", { type: "pane", of: "cards" }],
]);

/** The callout kind a name (or alias, any case) stands for, else null. Shared with the `> [!KIND]` quote form. */
export function calloutKindOf(name: string): CalloutKind | null {
  return CALLOUTS.get(name.toLowerCase()) ?? null;
}

function kindOf(name: string): Kind | null {
  const lower = name.toLowerCase();
  const known = NAMES.get(lower);
  if (known) return known;
  const callout = CALLOUTS.get(lower);
  return callout ? { type: "callout", kind: callout } : null;
}

const HAS_DIRECTIVE_RE = /^ {0,3}:{3,}/m;
const OPENER_RE = /^ {0,3}(:{3,})[ \t]*([A-Za-z][A-Za-z0-9-]*)(?=$|[ \t[])(.*)$/;
const CLOSER_RE = /^ {0,3}(:{3,})[ \t]*$/;
const FENCE_OPEN_RE = /^ {0,3}(`{3,}|~{3,})(.*)$/;
const FENCE_CLOSE_RE = /^ {0,3}(`{3,}|~{3,})[ \t]*$/;

/** Cheap pre-check: some line starts (after at most 3 spaces) with three or more colons. */
export function hasDirective(text: string): boolean {
  return HAS_DIRECTIVE_RE.test(text);
}

function titleOf(rest: string): string {
  const t = rest.replace(/^[ \t]+|[ \t]+$/g, "");
  if (t.startsWith("[") && t.endsWith("]") && t.length >= 2) return t.slice(1, -1).replace(/^[ \t]+|[ \t]+$/g, "");
  return t;
}

/** A pane before its group is known: grouped when the block that holds it closes. */
interface RawPane {
  type: "pane";
  of: GroupType;
  title: string;
  children: MdBlock[];
}

type Raw = MdBlock | RawPane;

interface Frame {
  /** null for the document itself. */
  kind: Kind | null;
  colons: number;
  title: string;
  out: Raw[];
  buf: string[];
}

function flush(f: Frame): void {
  if (f.buf.length === 0) return;
  // Whitespace-only text between directives is dropped; anything else keeps its lines unchanged.
  if (f.buf.some((l) => l.trim() !== "")) f.out.push({ type: "md", text: f.buf.join("\n") });
  f.buf = [];
}

/** Outside a group: pane blocks one after another (same kind) form one implicit group. */
function settle(raw: Raw[]): MdBlock[] {
  const out: MdBlock[] = [];
  let run: { of: GroupType; panes: Pane[] } | null = null;
  for (const r of raw) {
    if (r.type !== "pane") {
      run = null;
      out.push(r);
      continue;
    }
    if (!run || run.of !== r.of) {
      run = { of: r.of, panes: [] };
      out.push({ type: r.of, panes: run.panes });
    }
    run.panes.push({ title: r.title, children: r.children });
  }
  return out;
}

/** Inside a group: each pane block is a pane; other content joins the pane before it. */
function panesOf(raw: Raw[]): Pane[] {
  const panes: Pane[] = [];
  for (const r of raw) {
    if (r.type === "pane") {
      panes.push({ title: r.title, children: r.children });
      continue;
    }
    if (panes.length === 0) panes.push({ title: "", children: [] });
    panes[panes.length - 1].children.push(r);
  }
  return panes;
}

function build(f: Frame, kind: Kind): Raw {
  switch (kind.type) {
    case "pane":
      return { type: "pane", of: kind.of, title: f.title, children: settle(f.out) };
    case "tabs":
    case "columns":
    case "cards":
      return { type: kind.type, panes: panesOf(f.out) };
    case "callout":
      return { type: "callout", kind: kind.kind, title: f.title, children: settle(f.out) };
    case "details":
      return { type: "details", title: f.title, children: settle(f.out) };
    default:
      return { type: kind.type, title: f.title, children: settle(f.out) };
  }
}

export function parseDirectives(text: string): MdBlock[] {
  const root: Frame = { kind: null, colons: 0, title: "", out: [], buf: [] };
  const stack: Frame[] = [root];
  let fence: { ch: string; len: number } | null = null;

  const closeTop = (): void => {
    const f = stack.pop() as Frame;
    flush(f);
    stack[stack.length - 1].out.push(build(f, f.kind as Kind));
  };

  /** The stack index of the directive a closer of `m` colons closes, else -1. */
  const target = (m: number): number => {
    for (let i = stack.length - 1; i > 0; i -= 1) if (stack[i].colons === m) return i;
    for (let i = stack.length - 1; i > 0; i -= 1) if (stack[i].colons < m) return i;
    return -1;
  };

  for (const raw of text.split("\n")) {
    // A CRLF line matches as its LF form; the stored line keeps its bytes.
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    const top = stack[stack.length - 1];
    if (fence) {
      const close = FENCE_CLOSE_RE.exec(line);
      if (close && close[1][0] === fence.ch && close[1].length >= fence.len) fence = null;
      top.buf.push(raw);
      continue;
    }
    // Only a colon line can be a directive; the fence check covers the rest.
    if (line.indexOf(":::") === -1) {
      const open = FENCE_OPEN_RE.exec(line);
      // A backtick fence's info string holds no backtick (that would be inline code).
      if (open && (open[1][0] === "~" || !open[2].includes("`"))) fence = { ch: open[1][0], len: open[1].length };
      top.buf.push(raw);
      continue;
    }
    const closer = CLOSER_RE.exec(line);
    if (closer) {
      const at = target(closer[1].length);
      if (at === -1) {
        top.buf.push(raw);
        continue;
      }
      while (stack.length > at) closeTop();
      continue;
    }
    const opener = OPENER_RE.exec(line);
    const kind = opener ? kindOf(opener[2]) : null;
    if (!opener || !kind) {
      // `~~~ :::` and the like: a fence whose info string holds colons.
      const open = FENCE_OPEN_RE.exec(line);
      if (open && (open[1][0] === "~" || !open[2].includes("`"))) fence = { ch: open[1][0], len: open[1].length };
      top.buf.push(raw);
      continue;
    }
    // A tab never nests directly in a tab: opening a pane closes an open pane of its kind.
    if (kind.type === "pane" && top.kind?.type === "pane" && top.kind.of === kind.of) closeTop();
    flush(stack[stack.length - 1]);
    stack.push({ kind, colons: opener[1].length, title: titleOf(opener[3]), out: [], buf: [] });
  }
  while (stack.length > 1) closeTop();
  flush(root);
  return settle(root.out);
}
