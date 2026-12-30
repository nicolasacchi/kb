// PERMCARD - what a permission question says on its card: one plain sentence (who wants to do what, in which project
// folder), the exact command or path, and what kb does not know of it. Two things carry such a question: a request on
// the Dispatch board (all of the argument), and the live row of a session (one line of it, or none). Pure; the page
// makes up no word about what is not there.

import type { DispatchAct } from "../api/dispatch";
import type { LiveStatusRow } from "../api/sessions";
import { shownLines } from "../terminal/answer/answerModel";
import { agentName } from "../terminal/harnessCaps";
import { permFlags } from "./dispatchBoard";
import { rowRequest } from "./liveRowWire";
import { HARD_ACTS, hardActs, type HardAct } from "./permissionActs";

export interface PermissionFacts {
  /** The one sentence. */
  says: string;
  /** The project folder in full; undefined while only its name is known, or nothing. */
  folder?: string;
  /** The command, the path or the values; undefined when kb was not told. */
  text?: string;
  acts: HardAct[];
  /** What is not known or not shown, one plain sentence each. */
  notes: string[];
}

/** The last words of a value that the hook or the daemon cut. */
const CUT_MARK = "...[truncated]";
/** The tool name omp posts a plan review under (`PLAN_REVIEW_TOOL` in the kb-memory omp extension). */
export const PLAN_REVIEW_TOOL = "plan_review";

const COUNT = new Intl.NumberFormat("en-US");
/** "2,431 characters" */
export const charsText = (n: number): string => `${COUNT.format(n)} ${n === 1 ? "character" : "characters"}`;

/** Tools whose question names a file, and the ones among them that write it. */
const WRITES: ReadonlySet<string> = new Set(["write", "edit", "multiedit", "notebookedit"]);

const DOING: Readonly<Record<string, string>> = {
  bash: "run a command",
  write: "write a file",
  edit: "change a file",
  multiedit: "change a file",
  notebookedit: "change a file",
  read: "read a file",
  webfetch: "open an address",
  fetch: "open an address",
  websearch: "search the web",
  web_search: "search the web",
};

/** "run a command", "use the tool "x" of the MCP server "y"". A tool without words of its own is named as it is. */
export function doingWords(tool: string | undefined): string {
  if (tool === undefined) return "do something that needs your permission";
  const known = Object.prototype.hasOwnProperty.call(DOING, tool.toLowerCase()) ? DOING[tool.toLowerCase()] : undefined;
  if (known !== undefined) return known;
  const mcp = /^mcp__(.+?)__(.+)$/.exec(tool);
  return mcp !== null ? `use the tool "${mcp[2]}" of the MCP server "${mcp[1]}"` : `use the tool "${tool}"`;
}

const lastPart = (path: string): string => path.replace(/\/+$/, "").split("/").pop() ?? "";
const nonEmpty = (s: string | undefined): string | undefined => (s !== undefined && s.trim() !== "" ? s : undefined);

export const NO_FOLDER = "kb does not know the project folder.";
export const NO_TEXT = "kb was not told more than this. Look at the terminal.";
export const FIRST_LINE = "This is at most the first line. The terminal shows all of it.";
export const SHORT_VALUES = "Long values can be shortened here. The terminal shows all of them.";
export const NOT_THE_CONTENT = "The new text of the file is not shown here.";
export const NOT_THE_PLAN = "Only the title of the plan is shown here. The plan is in the terminal.";
export const IN_BACKGROUND = "It goes on in the background.";

function sentence(who: string, askedBy: string | undefined, doing: string, folder: string | undefined): string {
  const asks = askedBy !== undefined ? `The helper "${askedBy}" of ${who}` : who;
  return `${asks} wants to ${doing}${folder !== undefined ? `, in the project folder ${folder}` : ""}.`;
}

type Request = Pick<DispatchAct, "answers" | "to" | "shown_text" | "shown_cut" | "cwd" | "asked_by">;

/** Only omp posts a plan review; a tool that merely has this name on another harness is an ordinary approval. */
export function isPlanReview(a: Pick<DispatchAct, "answers" | "to">): boolean {
  return a.to?.harness === "omp" && a.answers?.tool === PLAN_REVIEW_TOOL;
}

/** The facts of a request on the Dispatch board. */
export function factsOfRequest(a: Request): PermissionFacts {
  const tool = a.answers?.tool;
  const short = nonEmpty(a.answers?.args_scrubbed);
  const text = nonEmpty(a.shown_text) ?? (short === "(no arguments)" ? undefined : short);
  const name = tool?.toLowerCase() ?? "";
  const plan = isPlanReview(a);
  const folder = nonEmpty(a.cwd) !== undefined ? lastPart(a.cwd ?? "") : nonEmpty(a.to?.cwd_basename);
  const cut = a.shown_cut === true || text?.endsWith(CUT_MARK) === true;
  const notes: string[] = [];
  if (text === undefined) notes.push(NO_TEXT);
  else if (cut) notes.push(`This is not all of it: kb got ${charsText([...text].length)}. The rest is in the terminal.`);
  else if (a.shown_text === undefined && name !== "bash" && name !== "read" && !WRITES.has(name) && !plan) notes.push(SHORT_VALUES);
  if (plan) notes.push(NOT_THE_PLAN);
  if (WRITES.has(name)) notes.push(NOT_THE_CONTENT);
  if (name === "bash" && a.shown_text !== undefined && permFlags(a.answers?.args_scrubbed ?? "").background) notes.push(IN_BACKGROUND);
  if (folder === undefined) notes.push(NO_FOLDER);
  return {
    says: sentence(agentName(a.to?.harness ?? ""), a.asked_by, plan ? "start on its plan" : doingWords(tool), folder),
    ...(nonEmpty(a.cwd) !== undefined ? { folder: a.cwd } : {}),
    ...(text !== undefined ? { text } : {}),
    acts: plan ? [] : hardActs({ tool, text, folder: a.cwd }),
    notes,
  };
}

/** A line of the screen without what a program draws before the command. */
const COMMAND_LEAD = /^\s*(?:bash:|\$|\u2502)?\s*/i;

/**
 * What omp reports of its approval is the reason of it (an older hook, and a tool without a command, a path or an
 * address) or what it wants to run. The reason also stands in the words of the beat, "<tool>: <reason>".
 */
function isOmpReason(row: LiveStatusRow, tool: string | undefined, reported: string): boolean {
  const uncut = (s: string): string => s.replace(/\u2026$/, "").trim();
  const beat = row.detail_reason ?? "";
  const why = uncut(tool !== undefined && beat.startsWith(`${tool}: `) ? beat.slice(tool.length + 2) : beat);
  const said = uncut(reported);
  // Without those words nothing tells the two apart: it is not shown as a command.
  return why === "" || said.startsWith(why) || why.startsWith(said);
}

/**
 * The facts of the question a live row reports. `screen`: the prompt as the terminal shows it, which is all of the
 * question; it takes the place of the reported line, and what is on the list is looked for in both.
 */
export function factsOfRow(row: LiveStatusRow, harness: string, screen: readonly string[] = []): PermissionFacts {
  const request = rowRequest(row);
  const tool = request?.tool ?? nonEmpty(row.blocked_tool);
  const reported = nonEmpty(request?.summary);
  const folder = nonEmpty(row.cwd) !== undefined ? lastPart(row.cwd ?? "") : nonEmpty(row.project);
  const ompReason = harness === "omp" && reported !== undefined && isOmpReason(row, tool, reported);
  // An older hook has only such words.
  const reason = ompReason ? reported : request === undefined ? nonEmpty(row.detail_reason) : undefined;
  const line = !ompReason && reported !== undefined ? shownLines([reported])[0] : undefined;
  const text = screen.length > 0 ? screen.join("\n") : line;
  const notes: string[] = [];
  if (screen.length === 0) {
    if (text === undefined) notes.push(NO_TEXT);
    else notes.push(FIRST_LINE);
    if (reason !== undefined) notes.push(`${agentName(harness)} says: ${shownLines([reason])[0]}`);
  }
  if (folder === undefined) notes.push(NO_FOLDER);
  const full = row.cwd?.startsWith("/") === true ? row.cwd : undefined;
  const found = [
    ...hardActs({ tool, text: line, folder: full }),
    ...(tool?.toLowerCase() === "bash" ? hardActs({ tool, text: screen.map((l) => l.replace(COMMAND_LEAD, "")).join("\n"), folder: full }) : []),
  ];
  return {
    says: sentence(agentName(harness), request?.asked_by, doingWords(tool), folder),
    ...(full !== undefined ? { folder: full } : {}),
    ...(text !== undefined ? { text } : {}),
    acts: HARD_ACTS.filter((a) => found.includes(a)),
    notes,
  };
}
