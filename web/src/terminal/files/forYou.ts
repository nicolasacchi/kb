// The list "For you" of the Files tab: what the agent of this session made to be looked at. Pure: no React, no
// request. Newest first; what an earlier turn left stays.
//
// What is in it:
//   A. The documents of this session in kb. Always.
//   B. A page, picture, Markdown, SVG or PDF in the terminal's folder that the agent MADE and that the closing answer
//      of a turn NAMES. Made: it wrote the file whole, or the file changed during that turn and no tool edited it (a
//      chart from a script). An edited file is a change and stays in Changes, even when it is named; code is never here.
//   C. The pictures a tool made, where the program keeps them. One the agent only looked at is not here.
// Of one file in A and B only the document stands. More than PICTURES_APART pictures of one turn are one row.
//
// The whole conversation is long, so only what this needs of each turn is kept (`turnFiles`): paths, times, the
// closing answer where it can name a file.

import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import type { Turn } from "../../api/generated/Turn";
import { groupTurns, type TurnBlock } from "../convview/convKinds";
import { promptText } from "../convview/convState";
import { fullAnswerOf } from "../rail/convAnswer";
import { baseOf, extOf, isGone, kindOf, mentions, pathIn, secondsOf, startOf, toolPictures } from "../review/toSeeModel";
import { CAPTURE_SLACK_SECS, toolFiles } from "../review/turnFiles";

/** So many pictures of one turn have a row each. */
export const PICTURES_APART = 3;
/** A closing answer is a page or two; a longer one is cut here. */
const ANSWER_MAX = 50_000;

/** What is kept of one prompt and what the agent did after it. */
export interface TurnFiles {
  readonly id: string;
  /** Its start is known: the prompt was read with it. */
  readonly whole: boolean;
  /** Unix seconds of its first and last entry; null when not known. */
  readonly began: number | null;
  readonly ended: number | null;
  /** The closing answer; "" when it names no file. */
  readonly answer: string;
  /** The files it wrote whole, with the time. */
  readonly made: readonly (readonly [path: string, at: number])[];
  readonly edited: readonly string[];
  readonly pictures: readonly { readonly sha: string; readonly at: number }[];
}

const NAMES_ONE = /\.(png|jpe?g|gif|webp|avif|html?|pdf|md|markdown|svg)\b|\//i;

/** A human turn without words (a notice) belongs to the prompt before it. */
function exchanges(turns: readonly Turn[]): TurnBlock[] {
  const out: TurnBlock[] = [];
  for (const b of groupTurns(turns).blocks) {
    const last = out[out.length - 1];
    if (last !== undefined && b.human !== null && promptText(b.human).trim() === "") last.assistants.push(...b.assistants);
    else out.push({ human: b.human, assistants: [...b.assistants] });
  }
  return out;
}

export function turnFiles(turns: readonly Turn[]): TurnFiles[] {
  return exchanges(turns).flatMap(({ human, assistants }): TurnFiles[] => {
    if (assistants.length === 0) return [];
    const files = toolFiles(assistants);
    const answer = fullAnswerOf(assistants, 0, null) ?? "";
    const times = assistants.flatMap((t) => secondsOf(t.ts) ?? []);
    return [
      {
        id: human?.id ?? assistants[0].id,
        whole: human !== null,
        began: startOf(assistants),
        ended: times.length === 0 ? null : Math.max(...times),
        answer: NAMES_ONE.test(answer) ? answer.slice(0, ANSWER_MAX) : "",
        made: files.filter((f) => f.made).map((f) => [f.path, secondsOf(f.turn.ts) ?? 0] as const),
        edited: files.filter((f) => !f.made).map((f) => f.path),
        pictures: toolPictures(assistants).shown.map(({ sha, at }) => ({ sha, at })),
      },
    ];
  });
}

/** The turns of an earlier read of the whole and of a later one of its end. The end's first turn may be cut off. */
export function joinTurns(all: readonly TurnFiles[], end: readonly TurnFiles[]): TurnFiles[] {
  const out = new Map(all.map((t) => [t.id, t]));
  const known = (t: TurnFiles): boolean => all.some((a) => (a.ended ?? 0) >= (t.ended ?? 0));
  for (const t of end) if (t.whole || !known(t)) out.set(t.id, t);
  return [...out.values()];
}

/** Whether the folder has to be asked: a turn names something, or wrote it. */
export const asksFolder = (turns: readonly TurnFiles[]): boolean => turns.some((t) => t.answer !== "");

interface Common {
  readonly key: string;
  readonly name: string;
  /** Unix seconds; 0 when not known. */
  readonly at: number;
}
export interface FolderFile extends Common {
  readonly kind: "file";
  /** Below the terminal's folder. */
  readonly path: string;
  /** Null when no listing said it. */
  readonly bytes: number | null;
}
export interface ToolPicture extends Common {
  readonly kind: "picture";
  readonly sha: string;
}
export interface KbDocument extends Common {
  readonly kind: "kb";
  readonly doc: SessionMemoryHit;
}
/** Many pictures of one turn. */
export interface Pictures extends Common {
  readonly kind: "pictures";
  readonly items: readonly (FolderFile | ToolPicture)[];
}
export type ForYouRow = FolderFile | ToolPicture | KbDocument | Pictures;

export interface ForYouSources {
  /** The terminal's folder; undefined when not known: no file of it is shown. */
  readonly cwd: string | undefined;
  readonly turns: readonly TurnFiles[];
  /** The program keeps the pictures of its tools where they can be read. */
  readonly stored: boolean;
  /** The files of the folder that changed since the terminal started; null when it cannot say. */
  readonly recent: TermRecentAnswer | null;
  /** The documents of this session in kb. */
  readonly docs: readonly SessionMemoryHit[];
}

const isPicture = (f: { kind: string; name: string }): boolean => f.kind === "picture" || kindOf(extOf(f.name)) === "picture";

function filesOf(cwd: string, t: TurnFiles, recent: TermRecentAnswer | null, edited: ReadonlySet<string>): FolderFile[] {
  if (t.answer === "") return [];
  const names = (path: string): boolean => {
    if (mentions(t.answer, baseOf(path))) return true;
    // "The screenshots are in shots/" names every picture in there.
    const folder = path.slice(0, path.lastIndexOf("/") + 1);
    return folder !== "" && kindOf(extOf(baseOf(path))) === "picture" && t.answer.includes(folder);
  };
  const out = new Map<string, FolderFile>();
  const put = (path: string, at: number, bytes: number | null): void => void out.set(path, { kind: "file", key: `file:${path}`, name: baseOf(path), at, path, bytes });
  const listed = new Map((recent?.entries ?? []).map((e) => [e.path, e]));
  for (const [raw, at] of t.made) {
    const path = pathIn(cwd, raw);
    if (path === null || kindOf(extOf(baseOf(path))) === undefined || !names(path)) continue;
    const e = listed.get(path);
    if (e !== undefined) put(path, e.mtime_unix, e.bytes);
    else if (!isGone(recent, path, t.began)) put(path, at, null);
  }
  const { began, ended } = t;
  if (began === null || ended === null) return [...out.values()];
  for (const e of listed.values()) {
    if (out.has(e.path) || edited.has(e.path) || kindOf(extOf(e.name)) === undefined) continue;
    // File times are whole seconds: one in the very second the turn began may be from before it.
    if (e.mtime_unix > began && e.mtime_unix <= ended + CAPTURE_SLACK_SECS && names(e.path)) put(e.path, e.mtime_unix, e.bytes);
  }
  return [...out.values()];
}

const newest = (a: Common, b: Common): number => b.at - a.at || (a.key < b.key ? -1 : 1);

export function forYou({ cwd, turns, stored, recent, docs }: ForYouSources): ForYouRow[] {
  const root = cwd?.replace(/\/+$/, "");
  const inKb = new Set(docs.map((d) => d.path));
  const edited = new Set(turns.flatMap((t) => (cwd === undefined ? [] : t.edited.flatMap((p) => pathIn(cwd, p) ?? []))));
  // Newest turn first: a file that several name, and a picture that several show, stands once, with the newest.
  const seen = new Set<string>();
  const out: ForYouRow[] = docs.map((doc) => ({ kind: "kb", key: `kb:${doc.kb}/${doc.id}`, name: doc.title.trim() || baseOf(doc.source_relative), at: doc.mtime_unix ?? 0, doc }));
  for (const t of [...turns].reverse()) {
    const files = cwd === undefined ? [] : filesOf(cwd, t, recent, edited).filter((f) => !inKb.has(`${root}/${f.path}`));
    const shown = stored ? t.pictures.map(({ sha, at }): ToolPicture => ({ kind: "picture", key: `shown:${sha}`, name: "Picture from the conversation", at, sha })) : [];
    const fresh = [...files, ...shown].filter((f) => !seen.has(f.key));
    for (const f of fresh) seen.add(f.key);
    const pictures = fresh.filter(isPicture).sort(newest);
    if (pictures.length <= PICTURES_APART) out.push(...fresh);
    else {
      out.push(...fresh.filter((f) => !isPicture(f)));
      out.push({ kind: "pictures", key: `pictures:${t.id}`, name: `${pictures.length} pictures`, at: pictures[0].at, items: pictures });
    }
  }
  // Two files of one name are told apart by their folders.
  const names = new Map<string, number>();
  for (const r of out) if (r.kind === "file") names.set(r.name, (names.get(r.name) ?? 0) + 1);
  return out.map((r) => (r.kind === "file" && (names.get(r.name) ?? 0) > 1 ? { ...r, name: r.path } : r)).sort(newest);
}

/** The files of the terminal's folder that stand in these rows. */
export const folderPaths = (rows: readonly ForYouRow[]): Set<string> =>
  new Set(rows.flatMap((r) => (r.kind === "file" ? [r.path] : r.kind === "pictures" ? r.items.flatMap((i) => (i.kind === "file" ? [i.path] : [])) : [])));
