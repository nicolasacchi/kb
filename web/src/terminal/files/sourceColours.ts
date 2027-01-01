// The colours of a text file: which part is a comment, a string, a name. CodeMirror's parsers without its editor: they
// give ranges, `SourceText.tsx` makes text nodes of them. A chunk of its own, loaded after the first file is on the
// screen. The classes are kb-code's roles (`--syn-*`), which every theme has and which read on every ground.

import { cssLanguage } from "@codemirror/lang-css";
import { htmlLanguage } from "@codemirror/lang-html";
import { jsxLanguage, tsxLanguage, typescriptLanguage } from "@codemirror/lang-javascript";
import { StreamLanguage, type StreamParser } from "@codemirror/language";
import { c, cpp, csharp, java, kotlin } from "@codemirror/legacy-modes/mode/clike";
import { diff } from "@codemirror/legacy-modes/mode/diff";
import { dockerFile } from "@codemirror/legacy-modes/mode/dockerfile";
import { go } from "@codemirror/legacy-modes/mode/go";
import { lua } from "@codemirror/legacy-modes/mode/lua";
import { nginx } from "@codemirror/legacy-modes/mode/nginx";
import { properties } from "@codemirror/legacy-modes/mode/properties";
import { python } from "@codemirror/legacy-modes/mode/python";
import { ruby } from "@codemirror/legacy-modes/mode/ruby";
import { rust } from "@codemirror/legacy-modes/mode/rust";
import { shell } from "@codemirror/legacy-modes/mode/shell";
import { standardSQL } from "@codemirror/legacy-modes/mode/sql";
import { toml } from "@codemirror/legacy-modes/mode/toml";
import { xml } from "@codemirror/legacy-modes/mode/xml";
import { yaml } from "@codemirror/legacy-modes/mode/yaml";
import type { Parser } from "@lezer/common";
import { highlightCode, tagHighlighter, tags as t } from "@lezer/highlight";
import type { Lang } from "./fileLanguage";

/** A piece of a line and its class; "" for none. */
export type Piece = readonly [text: string, cls: string];
/** The lines between two places of the text, each in pieces. */
export type Paint = (from: number, to: number) => Piece[][];

/** JSON: a key and a value are told apart. */
const json: StreamParser<unknown> = {
  token(s) {
    if (s.eatSpace()) return null;
    if (s.match(/^"[^"\\]*(?:\\.[^"\\]*)*"?/)) return s.match(/^\s*:/, false) ? "propertyName" : "string";
    if (s.match(/^-?\d[\d.eE+-]*/)) return "number";
    if (s.match(/^(?:true|false|null)\b/)) return "atom";
    if (s.match(/^\/\/.*/)) return "comment";
    s.next();
    return null;
  },
};
/** The mode calls a key an atom. */
const yamlKeys: StreamParser<unknown> = {
  ...yaml,
  token(s, state) {
    const token = yaml.token(s, state);
    return token === "atom" ? "propertyName" : token;
  },
};

/**
 * A longer line stays in one colour. The modes try a word against patterns that need the square of its length, and a
 * line is one step, which nothing can interrupt: one word of 512 KiB in a C file held the page for minutes.
 */
const LINE_MAX = 5000;
const stream = (mode: StreamParser<unknown>) => (): Parser =>
  StreamLanguage.define<unknown>({
    ...mode,
    token(s, state) {
      if (s.string.length <= LINE_MAX) return mode.token(s, state);
      s.skipToEnd();
      return null;
    },
  }).parser;
const PARSERS: Readonly<Record<Lang, () => Parser>> = {
  c: stream(c),
  cpp: stream(cpp),
  csharp: stream(csharp),
  css: () => cssLanguage.parser,
  diff: stream(diff),
  docker: stream(dockerFile),
  go: stream(go),
  html: () => htmlLanguage.parser,
  ini: stream(properties),
  java: stream(java),
  js: () => jsxLanguage.parser,
  // Ours, and each of its patterns reads a letter once: JSON is often one line.
  json: () => StreamLanguage.define(json).parser,
  kotlin: stream(kotlin),
  lua: stream(lua),
  nginx: stream(nginx),
  python: stream(python),
  ruby: stream(ruby),
  rust: stream(rust),
  shell: stream(shell),
  sql: stream(standardSQL),
  toml: stream(toml),
  ts: () => typescriptLanguage.parser,
  tsx: () => tsxLanguage.parser,
  xml: stream(xml),
  yaml: stream(yamlKeys),
};
const made = new Map<Lang, Parser>();
function parserOf(lang: Lang): Parser {
  let parser = made.get(lang);
  if (parser === undefined) made.set(lang, (parser = PARSERS[lang]()));
  return parser;
}

const CLASSES = tagHighlighter([
  { tag: [t.keyword, t.tagName, t.modifier], class: "kb-syn-keyword" },
  { tag: [t.string, t.quote, t.inserted], class: "kb-syn-string" },
  { tag: [t.special(t.string), t.regexp, t.url], class: "kb-syn-special" },
  { tag: t.escape, class: "kb-syn-escape" },
  { tag: [t.comment, t.docString], class: "kb-syn-comment" },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.macroName], class: "kb-syn-function" },
  { tag: [t.typeName, t.className, t.namespace, t.heading], class: "kb-syn-type" },
  { tag: [t.number, t.color, t.unit, t.deleted], class: "kb-syn-number" },
  { tag: [t.bool, t.null, t.atom, t.self, t.standard(t.variableName)], class: "kb-syn-constant" },
  { tag: [t.propertyName, t.definition(t.variableName)], class: "kb-syn-property" },
  { tag: [t.attributeName, t.special(t.variableName), t.labelName], class: "kb-syn-attribute" },
  { tag: [t.operator, t.punctuation, t.meta], class: "kb-syn-quiet" },
]);

/** So long the page may stand still for one step. */
const STEP_MS = 8;
/** So long it may work in all. A broken file can ask for minutes and for all of the memory; then it stays in one colour. */
export const WORK_MS = 3000;

/** Reads `text` in short steps and calls `done` once, or never. Returns what gives it up. */
export function colour(lang: Lang, text: string, done: (paint: Paint) => void): () => void {
  const parse = parserOf(lang).startParse(text);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let worked = 0;
  const step = (): void => {
    const start = performance.now();
    const end = start + STEP_MS;
    do {
      const tree = parse.advance();
      if (tree === null) continue;
      done((from, to) => {
        const lines: Piece[][] = [[]];
        highlightCode(
          text,
          tree,
          CLASSES,
          (piece, cls) => lines[lines.length - 1].push([piece, cls]),
          () => lines.push([]),
          from,
          to,
        );
        return lines;
      });
      return;
    } while (performance.now() < end);
    worked += performance.now() - start;
    if (worked < WORK_MS) timer = setTimeout(step);
  };
  step();
  return () => clearTimeout(timer);
}
