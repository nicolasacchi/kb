// What there is to see from a finished turn: the pictures, pages and documents its agent made, the documents it wrote
// into kb, and the pictures it looked at. Pure: no React, no DOM, no request.
//
// A file is "of this turn" on two grounds only. The agent wrote it with a tool of its own, which the conversation
// says with its path. Or it changed while the agent worked AND the turn names it: a time alone would also take the
// file another agent wrote in the same folder, or all that a `git pull` brought. Without the time of the turn's first
// entry nothing goes by its time.
//
// A picture the agent read from a file can be of any age. It is not called made; it is shown last, as looked at.

import type { InputView } from "../../api/generated/InputView";
import type { Item } from "../../api/generated/Item";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import type { Turn } from "../../api/generated/Turn";
import { artifactHref } from "../../lib/artifactHref";
import { CAPTURE_SLACK_SECS, changedFiles } from "./turnFiles";

/** So many are shown; the rest is behind "and N more". */
export const SEE_SHOWN = 6;
/** More than this nobody looks through on a card. */
export const SEE_MAX = 60;

interface Common {
  readonly key: string;
  readonly name: string;
  /** Unix seconds; 0 when not known. */
  readonly at: number;
}
interface InFolder extends Common {
  /** Below the terminal's folder. */
  readonly path: string;
  readonly ext: string;
  /** Null when no listing said it. */
  readonly bytes: number | null;
}
export interface SeePicture extends InFolder {
  readonly kind: "picture";
}
export interface SeePaper extends InFolder {
  readonly kind: "page" | "document";
}
/** A file in the terminal's folder. */
export type SeeFile = SeePicture | SeePaper;
/** A picture a tool made and gave back to the agent. */
export interface SeeShown extends Common {
  readonly kind: "shown";
  readonly sha: string;
}
/** A picture the agent looked at; nothing says that it made it. */
export interface SeeLooked extends Common {
  readonly kind: "looked";
  readonly sha: string;
  /** What the agent read, as it named it; null when that is not known. */
  readonly path: string | null;
}
export interface SeeDoc extends Common {
  readonly kind: "kb";
  readonly kb: string;
  readonly href: string;
}
type SeeMade = SeeFile | SeeShown | SeeDoc;
export type SeeEntry = SeeMade | SeeLooked;

const KIND_OF: Readonly<Record<string, SeeFile["kind"] | undefined>> = {
  png: "picture",
  jpg: "picture",
  jpeg: "picture",
  gif: "picture",
  webp: "picture",
  avif: "picture",
  html: "page",
  htm: "page",
  pdf: "document",
  md: "document",
  markdown: "document",
  svg: "document",
};
/** What is few and made to be read comes first, so that twenty screenshots do not hide it. */
const RANK: Readonly<Record<SeeMade["kind"], number>> = { kb: 0, page: 1, picture: 2, shown: 2, document: 3 };

export const baseOf = (path: string): string => path.slice(path.lastIndexOf("/") + 1);
export function extOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).toLowerCase() : "";
}
export const kindOf = (ext: string): SeeFile["kind"] | undefined => (Object.hasOwn(KIND_OF, ext) ? KIND_OF[ext] : undefined);

/** The path below `cwd` of a path as the agent wrote it; null when it is not in there. */
export function pathIn(cwd: string, path: string): string | null {
  if (path.includes("://") || path.startsWith("~")) return null;
  let rest = path;
  if (path.startsWith("/")) {
    const root = cwd.replace(/\/+$/, "");
    if (root === "" || !path.startsWith(`${root}/`)) return null;
    rest = path.slice(root.length + 1);
  }
  const parts = rest.split("/").filter((s) => s !== "" && s !== ".");
  return parts.length === 0 || parts.includes("..") ? null : parts.join("/");
}

/** One spelling for each file, so that two ways to write its path are one. An address stays as it is. */
function wholePath(cwd: string, path: string): string {
  if (path.includes("://") || path.startsWith("~")) return path;
  const parts: string[] = [];
  for (const s of (path.startsWith("/") ? path : `${cwd}/${path}`).split("/")) {
    if (s === "..") parts.pop();
    else if (s !== "" && s !== ".") parts.push(s);
  }
  return `/${parts.join("/")}`;
}

/** How deep the runner's listing goes and what it never enters (`crates/kb-term/src/runner/recent.rs`). */
const LISTED_DEPTH = 3;
const NOT_LISTED: ReadonlySet<string> = new Set([".git", "node_modules", "target"]);

/** A file the listing had to have and has not: it was written in the turn and is gone again. */
export function isGone(recent: TermRecentAnswer | null, path: string, began: number | null): boolean {
  if (recent === null || recent.truncated || began === null || recent.since_unix > began) return false;
  const parts = path.split("/");
  return parts.length <= LISTED_DEPTH && !parts.slice(0, -1).some((s) => NOT_LISTED.has(s));
}

export function secondsOf(ts: string | null): number | null {
  const ms = ts === null ? Number.NaN : Date.parse(ts);
  return Number.isNaN(ms) ? null : Math.floor(ms / 1000);
}

/** The time of the turn's first entry: whatever its tools did came after it. */
export function startOf(turns: readonly Turn[]): number | null {
  let first: number | null = null;
  for (const t of turns) {
    const at = secondsOf(t.ts);
    if (at !== null && (first === null || at < first)) first = at;
  }
  return first;
}

/** All the text of the turn that can name a file. */
function wordsOf(turns: readonly Turn[]): string[] {
  const out: string[] = [];
  const add = (s: string | null | undefined): void => {
    if (s) out.push(s);
  };
  for (const t of turns) {
    for (const it of t.items) {
      if (it.item === "Prose" || (it.item === "PeerMessage" && it.sent)) add(it.text);
      else if (it.item === "KbCommand") {
        add(it.args);
        add(it.result_view);
      } else if (it.item === "ToolCall") {
        add(it.headline);
        if (it.view?.view === "shell") add(it.view.command);
        // A lean read leaves the input off.
        const input = it.input_view as InputView | undefined;
        if (input?.kind === "Small") add(input.pretty);
        add(it.result?.raw || it.result?.preview);
      }
    }
  }
  return out;
}

const PART_OF_NAME = /[\p{L}\p{N}_-]/u;
/** `text` has `name` as a whole name: `a.md` is not in `data.md`. */
export function mentions(text: string, name: string): boolean {
  for (let i = text.indexOf(name); i >= 0; i = text.indexOf(name, i + 1)) {
    if (!PART_OF_NAME.test(text.charAt(i - 1)) && !PART_OF_NAME.test(text.charAt(i + name.length))) return true;
  }
  return false;
}

/** Tools that show the agent a file that is there already, of whatever age. */
const READS = /^(read|view|view_?image|read_?file|notebook_?read)$/i;
const SHA256 = /^[0-9a-f]{64}$/;

type Call = Extract<Item, { item: "ToolCall" }>;

/**
 * The calls one of which gave the agent the picture at `i`: one alone when its result names the picture, else all that
 * stand right before it. A long result comes without its text and names nothing.
 */
function callsOf(items: readonly Item[], i: number, sha: string): Call[] {
  for (let j = i - 1; j >= 0; j -= 1) {
    const it = items[j];
    if (it.item === "ToolCall" && it.result?.raw.includes(sha)) return [it];
  }
  const out: Call[] = [];
  let j = i - 1;
  while (j >= 0 && items[j].item === "Image") j -= 1;
  for (; j >= 0; j -= 1) {
    const it = items[j];
    if (it.item !== "ToolCall") break;
    out.push(it);
  }
  return out;
}

interface Look {
  readonly sha: string;
  readonly path: string | null;
  readonly at: number;
}
interface ToolPictures {
  /** Made by the tool, a screenshot or a chart: each once. */
  readonly shown: readonly SeeShown[];
  /** Read from a file: every time, in order. */
  readonly looks: readonly Look[];
}
const NO_PICTURES: ToolPictures = { shown: [], looks: [] };

const unnamed = (n: number): string => `Picture ${n} from the conversation`;

/**
 * The pictures the turn's tools gave the agent. Where one of several calls read a file and nobody can say whose picture
 * it is, that the agent looked at it is all that is true.
 */
export function toolPictures(turns: readonly Turn[]): ToolPictures {
  const shown = new Map<string, SeeShown>();
  const looks: Look[] = [];
  for (const t of turns) {
    const at = secondsOf(t.ts) ?? 0;
    t.items.forEach((it, i) => {
      if (it.item !== "Image" || it.sha256 === null || !SHA256.test(it.sha256)) return;
      const sha = it.sha256;
      const calls = callsOf(t.items, i, sha);
      if (calls.some((c) => READS.test(c.name))) looks.push({ sha, at, path: calls.length === 1 ? calls[0].path_for_link || null : null });
      else if (!shown.has(sha)) shown.set(sha, { kind: "shown", key: `shown:${sha}`, name: unnamed(shown.size + 1), at, sha });
    });
  }
  return { shown: [...shown.values()], looks };
}

export interface SeeSources {
  /** The terminal's folder. */
  readonly cwd: string;
  /** Unix seconds the turn ended. */
  readonly finished: number;
  /** The agent's turns since the operator's last prompt. */
  readonly turns: readonly Turn[];
  /** The pictures of this conversation can be read by their hash (`keepsPictures`). */
  readonly stored: boolean;
  /** The files of the folder that changed since the terminal started; null when the runner cannot say. */
  readonly recent: TermRecentAnswer | null;
  /** The documents in kb with this session's id, of any turn. */
  readonly docs: readonly SessionMemoryHit[];
}

export function toSee({ cwd, finished, turns, stored, recent, docs }: SeeSources): SeeEntry[] {
  const began = startOf(turns);
  // File times are whole seconds: one in the very second the turn began may be from before it.
  const inTurn = (at: number | undefined): boolean => at !== undefined && began !== null && at > began && at <= finished + CAPTURE_SLACK_SECS;

  /** Each file the agent's own tools wrote, as it named it, with the time of the last write. */
  const wrote = new Map<string, number>();
  for (const t of turns) for (const path of changedFiles([t])) wrote.set(path, secondsOf(t.ts) ?? 0);

  const { shown, looks } = stored ? toolPictures(turns) : NO_PICTURES;
  const lookedAt = new Set(looks.flatMap((l) => (l.path === null ? [] : [wholePath(cwd, l.path)])));

  const out: SeeMade[] = [];
  const inKb = new Set<string>();
  for (const d of docs) {
    if (!wrote.has(d.path) && !inTurn(d.mtime_unix)) continue;
    inKb.add(d.path);
    out.push({ kind: "kb", key: `kb:${d.kb}/${d.id}`, name: d.title.trim() || baseOf(d.source_relative), at: d.mtime_unix ?? 0, kb: d.kb, href: artifactHref(d.kb, d.source_relative) });
  }

  const root = cwd.replace(/\/+$/, "");
  const files = new Map<string, SeeFile>();
  const put = (path: string, at: number, bytes: number | null): void => {
    const ext = extOf(baseOf(path));
    const kind = kindOf(ext);
    if (kind === undefined || inKb.has(`${root}/${path}`)) return;
    files.set(path, { kind, key: `file:${path}`, name: baseOf(path), at, path, ext, bytes });
  };
  const listed = new Map((recent?.entries ?? []).map((e) => [e.path, e]));
  for (const [raw, when] of wrote) {
    const path = pathIn(cwd, raw);
    if (path === null) continue;
    const e = listed.get(path);
    if (e === undefined) {
      if (!isGone(recent, path, began)) put(path, when, null);
    } else if (began === null || e.mtime_unix >= began) put(path, e.mtime_unix, e.bytes);
  }
  let words: string[] | null = null;
  for (const e of listed.values()) {
    const kind = kindOf(extOf(e.name));
    if (kind === undefined || files.has(e.path) || !inTurn(e.mtime_unix)) continue;
    words ??= wordsOf(turns);
    // "The screenshots are in shots/" names every picture in there.
    const folder = kind === "picture" && e.path.includes("/") ? e.path.slice(0, e.path.lastIndexOf("/") + 1) : null;
    if (lookedAt.has(wholePath(cwd, e.path)) || words.some((w) => mentions(w, e.name) || (folder !== null && w.includes(folder)))) put(e.path, e.mtime_unix, e.bytes);
  }

  // What stands already, by path and by bytes: a look at one of these is no entry of its own.
  const paths = new Set([...files.keys()].map((p) => wholePath(cwd, p)));
  const shas = new Set(shown.map((s) => s.sha));
  for (const l of looks) if (l.path !== null && paths.has(wholePath(cwd, l.path))) shas.add(l.sha);
  // From the newest back: each picture once, and of a path only what the agent saw there last.
  const last: Look[] = [];
  for (let i = looks.length - 1; i >= 0; i -= 1) {
    const l = looks[i];
    if (l.path !== null) {
      const path = wholePath(cwd, l.path);
      if (paths.has(path)) continue;
      paths.add(path);
    }
    if (shas.has(l.sha)) continue;
    shas.add(l.sha);
    last.push(l);
  }

  const names = new Map<string, number>();
  const count = (name: string): void => void names.set(name, (names.get(name) ?? 0) + 1);
  for (const f of files.values()) count(f.name);
  for (const l of last) if (l.path !== null) count(baseOf(l.path));
  const twice = (name: string): boolean => (names.get(name) ?? 0) > 1;
  // Two files of one name are told apart by their folders.
  for (const f of files.values()) out.push(twice(f.name) ? { ...f, name: f.path } : f);
  out.push(...shown);
  out.sort((a, b) => RANK[a.kind] - RANK[b.kind] || b.at - a.at || (a.key < b.key ? -1 : 1));

  let nameless = shown.length;
  const looked = last.map(({ sha, path, at }): SeeLooked => {
    let name: string;
    if (path === null) name = unnamed((nameless += 1));
    else name = twice(baseOf(path)) ? path.split("/").slice(-2).join("/") : baseOf(path) || path;
    return { kind: "looked", key: `looked:${sha}`, name, at, sha, path };
  });
  return [...out, ...looked].slice(0, SEE_MAX);
}
