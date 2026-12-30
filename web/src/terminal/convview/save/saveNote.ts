// An answer as a kb note: its title, its text, and the corpus it goes to. Pure, but for the last corpus per project
// (this browser's storage: names only) and the list of what was saved (this page's memory: gone with the page).
//
// The text is the Markdown the agent wrote. Two things in it are changed, because a note reads them differently than
// the conversation does, and both only outside code:
//   - `[[words]]` is plain text in an answer and a link in a note, so it becomes a code span;
//   - a picture that is not on the web would be a broken image, so its alt text stands in its place.
// Everything else stays, HTML included: the note view shows it as text, and the daemon takes a note's metadata from
// its front matter alone. The text cannot be that front matter, since the line that says where it is from is first.

import Markdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { KbSummary } from "../../../api/generated/KbSummary";
import { documentCorpora, type CorpusRow } from "../../../lib/corpora";
import { sessionTurnUrl } from "../../../lib/sessionsUrl";
import { parseWikilink } from "../../../lib/wikilink";

/** The parts of a Markdown syntax tree that are read here. */
interface MdNode {
  type?: string;
  value?: string;
  alt?: string | null;
  url?: string;
  identifier?: string;
  children?: MdNode[];
  position?: { start: { offset?: number }; end: { offset?: number } };
}

/** The tree the renderer itself works on, with every node's place in the source. */
function parse(text: string): MdNode {
  let root: MdNode = { type: "root" };
  const keep = () => (tree: MdNode) => {
    root = tree;
  };
  Markdown({ children: text, remarkPlugins: [remarkGfm, keep] });
  return root;
}

function each(node: MdNode, fn: (n: MdNode) => void): void {
  fn(node);
  for (const c of node.children ?? []) each(c, fn);
}

// ----- the title -----

export const TITLE_MAX = 80;

function plain(node: MdNode): string {
  if (node.type === "break") return " ";
  if (node.type === "html") return "";
  return node.value ?? node.alt ?? (node.children ?? []).map(plain).join("");
}

const oneLine = (s: string): string => s.replace(/\s+/g, " ").trim();

function cut(s: string): string {
  if (s.length <= TITLE_MAX) return s;
  const space = s.lastIndexOf(" ", TITLE_MAX);
  // A text with no space so early is cut between characters, never inside one.
  return (space > 0 ? s.slice(0, space) : s.slice(0, TITLE_MAX).replace(/[\uD800-\uDBFF]$/, "")).replace(/[\s,;:.]+$/, "");
}

/** The answer's first heading, else its first sentence, cut at a word. */
export function noteTitle(answer: string): string {
  const root = parse(answer);
  let heading = "";
  let paragraph = "";
  each(root, (n) => {
    if (n.type === "heading" && heading === "") heading = oneLine(plain(n));
    // A line of colons opens a block of the agent's own dialect: it is markup, not a sentence.
    else if (n.type === "paragraph" && paragraph === "" && !plain(n).startsWith(":::")) paragraph = oneLine(plain(n));
  });
  if (heading !== "") return cut(heading);
  const text = paragraph !== "" ? paragraph : oneLine(plain(root));
  const sentence = /^.*?[.!?](?=\s|$)/.exec(text)?.[0] ?? text;
  return cut(sentence).replace(/[.:]$/, "") || "Answer";
}

// ----- the text -----

/** `[[words]]` in the source of a text, with or without a backslash before a bracket. */
const DOUBLE_BRACKETS = /\\?\[\\?\[([^[\]\n]+?)\\?\]\\?\]/g;

function asNoteText(answer: string): { text: string; pictures: number } {
  const root = parse(answer);
  const targets = new Map<string, string>();
  each(root, (n) => {
    if (n.type === "definition" && n.identifier !== undefined && !targets.has(n.identifier)) targets.set(n.identifier, n.url ?? "");
  });
  const edits: Array<{ from: number; to: number; text: string }> = [];
  let pictures = 0;
  each(root, (n) => {
    const from = n.position?.start.offset;
    const to = n.position?.end.offset;
    if (from === undefined || to === undefined) return;
    if (n.type === "text") {
      for (const m of answer.slice(from, to).matchAll(DOUBLE_BRACKETS)) {
        const inner = m[1].replace(/\\([^\w\s|])/g, "$1");
        if (parseWikilink(inner) === null) continue;
        const tick = inner.includes("`") ? "``" : "`";
        const at = from + (m.index ?? 0);
        edits.push({ from: at, to: at + m[0].length, text: `${tick}[[${inner}]]${tick}` });
      }
    } else if (n.type === "image" || n.type === "imageReference") {
      const url = n.type === "image" ? n.url : targets.get(n.identifier ?? "");
      if (/^https?:/i.test(url ?? "")) return;
      pictures += 1;
      const alt = oneLine((n.alt ?? "").replace(/[\\`*[\]<>|]/g, " "));
      edits.push({ from, to, text: alt === "" ? "(picture)" : `(picture: ${alt})` });
    }
  });
  edits.sort((a, b) => a.from - b.from);
  let text = "";
  let done = 0;
  for (const e of edits) {
    text += answer.slice(done, e.from) + e.text;
    done = e.to;
  }
  return { text: text + answer.slice(done), pictures };
}

export interface NoteSource {
  sid: string;
  /** The session's name, as the page shows it. */
  name: string;
  /** The turn's own id; null when it has none that will still name it later. */
  turnId: string | null;
  /** When the answer was written (or now, when the transcript does not say). */
  when: Date;
}

/** One line of Markdown: where the text below it is from. */
export function sourceLine(s: NoteSource): string {
  const label = oneLine(s.name).replace(/[\\`*_[\]<>~|]/g, "\\$&");
  const date = s.when.toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric" });
  return `From the session [${label}](${sessionTurnUrl(s.sid, s.turnId)}), ${date}.`;
}

/** The note's Markdown: the source line, a line about pictures when there were any, the answer. */
export function noteBody(answer: string, source: NoteSource): string {
  const { text, pictures } = asNoteText(answer);
  const left =
    pictures === 0 ? "" : `${pictures === 1 ? "1 picture is" : `${pictures} pictures are`} not copied. Open the session to see ${pictures === 1 ? "it" : "them"}.\n\n`;
  return `${sourceLine(source)}\n\n${left}${text}${text.endsWith("\n") ? "" : "\n"}`;
}

/** The tags as typed, comma separated. */
export function tagList(typed: string): string[] {
  return typed
    .split(",")
    .map((t) => t.trim())
    .filter((t) => t !== "");
}

// ----- the corpus -----

type Corpus = CorpusRow & Pick<KbSummary, "project_slugs">;

/** The corpora a note is offered for: the ones that hold documents, not what agents remember or said. */
export function noteCorpora<T extends Corpus>(kbs: readonly T[]): T[] {
  return documentCorpora(kbs);
}

const CORPUS_KEY = "kb-save-answer-corpus";
const MAX_PROJECTS = 50;

/** project -> corpus, the last one used last. Anything unreadable is "nothing chosen yet". */
function chosen(): Array<[string, string]> {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(CORPUS_KEY) ?? "[]");
    if (!Array.isArray(v)) return [];
    return v.filter((e): e is [string, string] => Array.isArray(e) && typeof e[0] === "string" && typeof e[1] === "string");
  } catch {
    return [];
  }
}

export function rememberCorpus(project: string, kb: string): void {
  const next = [...chosen().filter(([p]) => p !== project), [project, kb]].slice(-MAX_PROJECTS);
  try {
    localStorage.setItem(CORPUS_KEY, JSON.stringify(next));
  } catch {
    // Private mode or a full storage: the choice is a convenience.
  }
}

/**
 * The last corpus chosen here for this project, else the one named like it, else `offered` (the project's by its folder
 * or by the configuration, `lib/saveIn.ts`), else the first; "" when there is none.
 */
export function defaultCorpus(corpora: readonly Corpus[], project: string, offered: string | null = null): string {
  const last = chosen().find(([p]) => p === project)?.[1];
  const own = (k: Corpus): boolean => k.name === project || k.project_slugs?.includes(project);
  return (corpora.find((k) => k.name === last) ?? corpora.find(own) ?? corpora.find((k) => k.name === offered) ?? corpora[0])?.name ?? "";
}

// ----- what was saved in this visit -----

export interface SavedNote {
  kb: string;
  /** The note's path in its corpus. */
  path: string;
}

// By the text and not by the turn: a turn gets its lasting id only with its capture, and an answer that went on
// after it was saved is another answer.
const saved = new Map<string, SavedNote>();
const keyOf = (sid: string, answer: string): string => `${sid}\n${answer}`;

export const savedNote = (sid: string, answer: string): SavedNote | null => saved.get(keyOf(sid, answer)) ?? null;

export function markSaved(sid: string, answer: string, note: SavedNote): void {
  saved.set(keyOf(sid, answer), note);
}

export function forgetSavedForTests(): void {
  saved.clear();
}
