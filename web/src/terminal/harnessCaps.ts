// One capability table for the terminal SPA's per-harness questions. A new
// `harness === "..."` literal elsewhere in the terminal code is a review finding:
// add a cell here instead. Pure: no React, no xterm.
//
// A capability that Claude has and omp has not needs its reason in `OMP_GAPS` (a test compares the two).

import type { IconName } from "@kb/ui/iconVerbs";
import { NO_AGENT_KEYS, type AgentKeys } from "./agentKeys";

export type HarnessCaps = {
  /** The harness has a conversation the reader (the Conversation view) can show. */
  conversation: boolean;
  /** `/bg` and Left hand the conversation to the harness's background supervisor: confirm first. */
  backgroundGuard: boolean;
  /**
   * Ctrl-O (0x0f) expands the harness's collapsed tool output, so the Expand control is offered. omp binds
   * `app.tools.expand` to it and answers "Tool output expansion: enabled" (seen on 19.9.0).
   */
  expandKey: boolean;
  /**
   * RUN: a prompt line that starts with `!` runs as a shell command in the harness's own shell mode, so the
   * Conversation view may offer Run on a shell code block.
   */
  bangShell: boolean;
  /**
   * It reads a file whose path stands on its prompt: a bare picture path becomes a picture chip, `@path` is read
   * with the message (`attach/promptRef.ts`; omp reads it only with a message that starts a turn, one sent while
   * it works carries the path). False: the path is written as a shell reads it.
   */
  readsRefs: boolean;
};

/** A key of the agent that has a row in More, because a phone cannot press it and nobody knows it by heart. */
export interface ExtraKey {
  id: string;
  label: string;
  icon: IconName;
  bytes: string;
}

interface Row extends HarnessCaps {
  name: string;
  /**
   * Its full-screen renderer keeps the prompt at the bottom of the screen, as the classic one does, so the
   * Conversation view can lie over the rows above it. The view itself reads the session's file, never the
   * screen. omp pins its input, approvals and questions there; nothing in this repo says the same of Claude.
   */
  fullscreenPromptBelow: boolean;
  /**
   * What it does with a message that is entered while it works. omp's own docs say it (Enter steers the running
   * turn, setting `steeringTarget`). Null: nothing in this repo says it.
   */
  whileWorking: string | null;
  /**
   * It keeps the pictures of a conversation in files named by their hash, where the runner finds them
   * (`/api/terms/media/{sha256}`). Claude keeps them inside the transcript: the live tail names their hash, and
   * nothing can be read by it.
   */
  keepsPictures: boolean;
  /**
   * The most lines one paste may have before the program opens a dialog that takes the keyboard. omp 17 asks at
   * 100 lines what to do with them. Null: it takes any number.
   */
  pasteLines: number | null;
  /** The blank columns it leaves before each line but the first of a text it copies by itself (OSC 52). */
  copyMargin: number;
  /** That text has the line breaks of the screen in its prose. Claude Code joins the lines itself. */
  copyBroken: boolean;
  /**
   * A picture file larger than this it does not take as a picture; the path stays on its prompt. Null: nothing
   * in this repo says of a limit.
   */
  pictureMaxBytes: number | null;
  /**
   * It does not report that its question was answered: a refused permission stays "blocked" until the next message,
   * an approved one until its tool has ended (docs/live-sessions.md, "Honest gaps"). Only where its screen can be
   * read for it (`attach/promptRef.ts`).
   */
  unblocksLate: boolean;
  /**
   * While it asks for an approval, Ctrl-O unfolds what it asks about (omp shortens a long command there). Nobody
   * says the same of Claude, whose question may read the key.
   */
  expandInApproval: boolean;
  /** The chords it binds that xterm sends nothing, or something else, for. */
  agentKeys: AgentKeys;
  /** Its keys with a row in More. */
  extraKeys: readonly ExtraKey[];
}

/** omp's own bindings, each tried on 19.9.0 through tmux with kb's configuration. */
const OMP_KEYS: AgentKeys = {
  // Send for after the turn; in an approval, approve.
  "ctrl+enter": "\u001b[13;5u",
  // Delete the word before the cursor.
  "ctrl+backspace": "\u001b[127;5u",
  // Show or hide the tool activity.
  "ctrl+shift+o": "\u001b[111;6u",
  // The previous model.
  "ctrl+shift+p": "\u001b[112;6u",
};
const OMP_ROWS: readonly ExtraKey[] = [
  { id: "tool-activity", label: "Show or hide tool activity", icon: "Tools", bytes: "\u001b[111;6u" },
  // Shift+Up: omp takes the newest queued message back onto its prompt.
  { id: "queued-message", label: "Edit the queued message", icon: "Pen", bytes: "\u001b[1;2A" },
];

const TABLE: Record<string, Row> = {
  claude: { conversation: true, backgroundGuard: true, expandKey: true, bangShell: true, readsRefs: true, name: "Claude", fullscreenPromptBelow: false, whileWorking: null, keepsPictures: false, expandInApproval: false, agentKeys: NO_AGENT_KEYS, extraKeys: [], pictureMaxBytes: null, unblocksLate: true, pasteLines: null, copyMargin: 0, copyBroken: false },
  omp: { conversation: true, backgroundGuard: false, expandKey: true, bangShell: true, readsRefs: true, name: "omp", fullscreenPromptBelow: true, whileWorking: "It takes the message into the running turn, unless you set that otherwise in omp.", keepsPictures: true, expandInApproval: true, agentKeys: OMP_KEYS, extraKeys: OMP_ROWS, pictureMaxBytes: 20 * 1024 * 1024, unblocksLate: false, pasteLines: 90, copyMargin: 1, copyBroken: true },
};

/** One cell of the table, by name. */
export type Capability = Exclude<keyof Row, "name">;

/** The two agents side by side, for the test that watches the gaps. */
export const CAPABILITIES: Readonly<Record<"claude" | "omp", Readonly<Row>>> = { claude: TABLE.claude, omp: TABLE.omp };

/**
 * What Claude has here and omp has not, each with the reason. A new cell that is filled for Claude alone fails
 * the test until omp is filled too, or its reason stands here.
 */
export const OMP_GAPS: Readonly<Partial<Record<Capability, string>>> = {
  backgroundGuard: "omp has no background supervisor that /bg or Left could hand the conversation to, so there is nothing to confirm.",
  unblocksLate: "omp reports that its question was answered at once, so its screen needs no second look.",
};

const UNKNOWN: Row = { conversation: false, backgroundGuard: false, expandKey: false, bangShell: false, readsRefs: false, name: "The agent", fullscreenPromptBelow: false, whileWorking: null, keepsPictures: false, expandInApproval: false, agentKeys: NO_AGENT_KEYS, extraKeys: [], pictureMaxBytes: null, unblocksLate: false, pasteLines: null, copyMargin: 0, copyBroken: false };

function row(harness: string): Row {
  return Object.prototype.hasOwnProperty.call(TABLE, harness) ? TABLE[harness] : UNKNOWN;
}

/**
 * `renderer` (FSR2) is the terminal's own renderer. On the alternate screen of
 * a `"fullscreen"` one the Conversation view is offered only where it can leave
 * the prompt visible. Everything else (classic, absent) is the harness row.
 */
export function harnessCaps(harness: string, renderer?: "classic" | "fullscreen"): HarnessCaps {
  const { conversation, backgroundGuard, expandKey, bangShell, readsRefs, fullscreenPromptBelow } = row(harness);
  return { conversation: conversation && (renderer !== "fullscreen" || fullscreenPromptBelow), backgroundGuard, expandKey, bangShell, readsRefs };
}

/**
 * The alternate screen of this terminal is the agent's own, with its prompt at the bottom: the Conversation
 * view lies over it as over the normal screen. False: a program on it has covered the agent.
 */
export function agentOnAltScreen(harness: string, renderer?: "classic" | "fullscreen"): boolean {
  return renderer === "fullscreen" && harnessCaps(harness, renderer).conversation;
}

/**
 * The chords that go to the agent in its own form now. `alt`: the alternate screen is up. A program on it that is
 * not the agent (an editor, a pager) keeps every key as it was.
 */
export function agentKeysNow(harness: string, renderer: "classic" | "fullscreen" | undefined, alt: boolean): AgentKeys {
  return alt && !agentOnAltScreen(harness, renderer) ? NO_AGENT_KEYS : row(harness).agentKeys;
}

/** The agent's keys that have a row in More. */
export function extraKeys(harness: string): readonly ExtraKey[] {
  return row(harness).extraKeys;
}

/** Expand may be pressed while the agent waits for an approval. */
export function expandInApproval(harness: string): boolean {
  return row(harness).expandInApproval;
}

/** What Find says when it opens over an agent that keeps its history to itself: why it sees only the screen. */
export function findScreenNote(harness: string): string {
  const note = `Find sees only this screen: ${agentName(harness)} scrolls its own history.`;
  return agentOnAltScreen(harness, "fullscreen") ? `${note} Open the Conversation to search all of it.` : note;
}

/** The same for the phone's Read, which then has nothing to open. */
export function readScreenNote(harness: string): string {
  const note = `Read has no history here: ${agentName(harness)} scrolls its own.`;
  return agentOnAltScreen(harness, "fullscreen") ? `${note} Open the Conversation to read it all.` : note;
}

/**
 * The commands that open no menu and ask nothing: they can be sent without the terminal on show. A command
 * that is not here may open one, whatever it is.
 */
const PLAIN_COMMANDS: Readonly<Record<string, readonly string[]>> = {
  claude: ["/clear", "/compact", "/init", "/review"],
  omp: ["/compact", "/kb-context", "/kb-desk", "/kb-distill", "/kb-slate", "/new", "/retry"],
};

/** `text` is one of those commands, with or without arguments, on one line. */
export function isPlainCommand(harness: string, text: string): boolean {
  const line = text.trim();
  if (/[\r\n]/.test(line) || !Object.prototype.hasOwnProperty.call(PLAIN_COMMANDS, harness)) return false;
  return PLAIN_COMMANDS[harness].includes(line.split(/\s/, 1)[0]);
}

/** The name the UI uses for the running agent. */
export function agentName(harness: string): string {
  return row(harness).name;
}

/** The most lines to put in one paste for this program. */
export function pasteLineLimit(harness: string): number {
  return row(harness).pasteLines ?? Number.POSITIVE_INFINITY;
}

/** The column its own copies start in, for `cleanCopy`. */
export function programCopyMargin(harness: string): number {
  return row(harness).copyMargin;
}

/** Its own copies have the line breaks of the screen in their prose. */
export function programCopyBroken(harness: string): boolean {
  return row(harness).copyBroken;
}

/** The page's names for a terminal with a shell in it, or with nobody knows what. */
const SHELLS: ReadonlySet<string> = new Set(["terminal", "shell", "bash", "fish", "sh", "zsh"]);

/**
 * Text of several lines may be pasted as text. An agent takes it; another program only when it is known to have
 * asked for bracketed paste (`brackets`); a shell never, where each line would be a command.
 */
export function takesLines(harness: string, brackets: boolean | null): boolean {
  if (brackets === false || SHELLS.has(harness)) return false;
  return row(harness) !== UNKNOWN || brackets === true;
}

/** The pictures of its conversations can be read by their hash. */
export function keepsPictures(harness: string): boolean {
  return row(harness).keepsPictures;
}

/** The largest picture file the harness takes as a picture, or null when no limit is known. */
export function pictureMaxBytes(harness: string): number | null {
  return row(harness).pictureMaxBytes;
}

/** Its "blocked" can be old, and its screen tells whether it still asks. */
export function unblocksLate(harness: string): boolean {
  return row(harness).unblocksLate;
}

/** What the harness does with a message that arrives while it works, or null when that is not known. */
export function takesWhileWorking(harness: string): string | null {
  return row(harness).whileWorking;
}

/**
 * The provider (omp's id for it) whose plan a harness runs on. Null: it runs models of many, and only the
 * status its session reports names the one in use. A harness that is not here: nobody knows.
 */
const PLAN_PROVIDERS: Readonly<Record<string, string | null>> = { claude: "anthropic", codex: "openai-codex", omp: null };

/** The provider of the plan a session of `harness` uses, or null when it is not known. */
export function planProvider(harness: string, reported: string | undefined): string | null {
  if (!Object.prototype.hasOwnProperty.call(PLAN_PROVIDERS, harness)) return null;
  return PLAN_PROVIDERS[harness] ?? (reported || null);
}

/** Why the Conversation view is unavailable in a full-screen Claude (the More row's reason). */
export const CONV_FULLSCREEN_REASON = "Not available: Claude was started with its own full-screen renderer";

/** Why it is unavailable where the program has no conversation (a shell) and no session is linked. */
export const CONV_NONE_REASON = "This program has no conversation";

/**
 * The program is known and has no conversation. `"terminal"` is the page's stand-in while nobody has said what
 * runs there: nothing is claimed about that one.
 */
export function hasNoConversation(harness: string): boolean {
  return harness !== "terminal" && !row(harness).conversation;
}
