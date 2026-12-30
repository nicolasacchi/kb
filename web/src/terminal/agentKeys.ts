// The key chords an agent binds and xterm cannot say: it sends nothing for Ctrl+Shift and a letter, a plain CR for
// Ctrl+Enter and 0x08 for Ctrl+Backspace. The bytes are the CSI-u form those agents read (`ESC [ code ; mods u`).
// Which agent has which is a cell of `harnessCaps.ts`. Pure: no React, no DOM, no xterm.

/** The chords a cell can name. */
export type AgentChord = "ctrl+enter" | "ctrl+backspace" | "ctrl+shift+o" | "ctrl+shift+p";

/** What the program gets for each chord it binds. Empty: xterm's own encoding for every key. */
export type AgentKeys = Readonly<Partial<Record<AgentChord, string>>>;

export const NO_AGENT_KEYS: AgentKeys = {};

export interface ChordEvent {
  readonly key: string;
  readonly ctrlKey: boolean;
  readonly shiftKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  readonly isComposing?: boolean;
}

/** The bytes of a pressed key, or null: not a chord of this agent. */
export function agentKeyBytes(ev: ChordEvent, keys: AgentKeys): string | null {
  // Alt chords are kb's own or a character of the layout (AltGr is Ctrl and Alt); Meta is the system's.
  if (!ev.ctrlKey || ev.altKey || ev.metaKey || ev.isComposing === true) return null;
  const chord = `ctrl+${ev.shiftKey ? "shift+" : ""}${ev.key.toLowerCase()}`;
  return Object.prototype.hasOwnProperty.call(keys, chord) ? (keys[chord as AgentChord] ?? null) : null;
}
