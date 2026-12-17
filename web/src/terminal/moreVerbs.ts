// DK-TERM-A - the desktop More menu's verbs: ONE order, one icon each, the destructive one last. Plain data
// (no JSX), so a unit test can compare the order with the phone More sheet's rows and a styling change cannot
// reorder a menu. `TerminalPanel` maps each id to its handler; this file knows no state.

import type { IconName } from "@kb/ui/iconVerbs";

export type MoreVerbId =
  | "conversation"
  | "raw"
  | "fit"
  | "release"
  | "commands"
  | "find"
  | "expand"
  | "fullscreen"
  | "screenReader"
  | "readouts"
  | "guide"
  | "end";

export interface MoreVerb {
  id: MoreVerbId;
  label: string;
  icon: IconName;
  tone?: "danger";
}

/** The menu's groups, top to bottom. End is alone in the last group, after a rule. */
export const VERBS_GROUP: readonly MoreVerb[] = [
  { id: "conversation", label: "Conversation", icon: "Comment" },
  { id: "raw", label: "Raw terminal", icon: "Terminal" },
  { id: "fit", label: "Fit to window", icon: "Frame" },
  { id: "release", label: "Release grid", icon: "Swap" },
  { id: "commands", label: "Commands", icon: "Cmd" },
  { id: "find", label: "Find", icon: "Search" },
  { id: "expand", label: "Expand output", icon: "Chevron" },
  { id: "fullscreen", label: "Full screen", icon: "Expand" },
];

/** Under the "View" heading. */
export const VIEW_GROUP: readonly MoreVerb[] = [
  { id: "screenReader", label: "Screen reader mode", icon: "Eye" },
  { id: "readouts", label: "Readouts", icon: "Info" },
  { id: "guide", label: "Icon guide", icon: "Info" },
];

export const END_VERB: MoreVerb = { id: "end", label: "End", icon: "Stop", tone: "danger" };

/** Every verb in menu order. */
export const MORE_VERBS: readonly MoreVerb[] = [...VERBS_GROUP, ...VIEW_GROUP, END_VERB];

export const MORE_VERB_IDS: readonly MoreVerbId[] = MORE_VERBS.map((v) => v.id);

/** The words the End row wears: a dead or stale terminal is removed, a live one is ended. */
export function endLabel(remove: boolean): string {
  return remove ? "Remove" : "End";
}

/** The icon-only title-bar verbs and what each is called (the Icon guide row lists them). */
export const BAR_GUIDE: readonly { icon: IconName; name: string; what: string }[] = [
  { icon: "TerminalHub", name: "Terminals", what: "Switch to another terminal." },
  { icon: "Search", name: "Find", what: "Search the terminal's scrollback." },
  { icon: "Expand", name: "Full screen", what: "Fill the screen with the terminal." },
  { icon: "Panel", name: "Panels", what: "Show or hide the panels beside the terminal." },
  { icon: "More", name: "More", what: "Grid, commands, find, full screen and End." },
  { icon: "X", name: "Close", what: "Leave the terminal. It keeps running." },
];
