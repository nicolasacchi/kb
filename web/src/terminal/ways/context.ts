// WAYS-BUTTON - what the parts of a terminal's pane know of the ways of its conversation: the messages (`From here`),
// the More menus, the line above the prompt and the conversation after going back. One host per terminal
// (`WaysHost.tsx`). Null where there is none: another tool, a guessed session, a conversation that is no terminal's.

import { createContext } from "react";
import type { SessionWay } from "../../api/generated/SessionWay";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { Turn } from "../../api/generated/Turn";

/** Ask what to do at one of the person's messages. */
export const FromHereContext = createContext<((turn: Turn) => void) | null>(null);

export interface WaysHere {
  /** The last change kb made of this terminal's conversation; null = none, or not known yet. */
  step: TermWayStep | null;
  /** The answer to that is on its way. */
  pending: boolean;
  origin: SessionWay | undefined;
  /** This browser made that change, so the line above the prompt says it here. */
  mine: boolean;
  /** The conversation says itself where the terminal went back. Returns what ends that. */
  saysIt(): () => void;
}

export const WaysHereContext = createContext<WaysHere | null>(null);

export interface WaysMenu {
  /** `From an earlier message...` */
  openList(): void;
  /** `Switch to the earlier way`, while there is one. */
  toEarlier: (() => void) | null;
}

export const WaysMenuContext = createContext<WaysMenu | null>(null);
