// One capability table for the terminal SPA's per-harness questions. A new
// `harness === "..."` literal elsewhere in the terminal code is a review finding:
// add a cell here instead. Pure: no React, no xterm.

export type HarnessCaps = {
  /** The harness has a conversation the reader (the Conversation view) can show. */
  conversation: boolean;
  /** `/bg` and Left hand the conversation to the harness's background supervisor: confirm first. */
  backgroundGuard: boolean;
  /**
   * Ctrl-O (0x0f) expands the harness's collapsed tool output, so the Expand control is offered. omp is false:
   * nothing in this repo says what 0x0f does there (flip the cell when an owner supplies the evidence).
   */
  expandKey: boolean;
  /**
   * RUN: a prompt line that starts with `!` runs as a shell command in the harness's own shell mode, so the
   * Conversation view may offer Run on a shell code block.
   */
  bangShell: boolean;
};

const TABLE: Record<string, HarnessCaps & { name: string }> = {
  claude: { conversation: true, backgroundGuard: true, expandKey: true, bangShell: true, name: "Claude" },
  omp: { conversation: true, backgroundGuard: false, expandKey: false, bangShell: true, name: "omp" },
};

const UNKNOWN: HarnessCaps & { name: string } = { conversation: false, backgroundGuard: false, expandKey: false, bangShell: false, name: "The agent" };

function row(harness: string): HarnessCaps & { name: string } {
  return Object.prototype.hasOwnProperty.call(TABLE, harness) ? TABLE[harness] : UNKNOWN;
}

/**
 * `renderer` (FSR2) is the terminal's own renderer: a `"fullscreen"` Claude
 * runs on the alternate screen, where the prompt is not a box at the bottom
 * the Conversation view can leave visible, so it is not offered there.
 * Everything else (classic, absent) is the harness row.
 */
export function harnessCaps(harness: string, renderer?: "classic" | "fullscreen"): HarnessCaps {
  const { conversation, backgroundGuard, expandKey, bangShell } = row(harness);
  return { conversation: conversation && renderer !== "fullscreen", backgroundGuard, expandKey, bangShell };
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

/** Why the Conversation view is unavailable in a full-screen Claude (the More row's reason). */
export const CONV_FULLSCREEN_REASON = "Not available in full screen";
