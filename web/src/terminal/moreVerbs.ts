// DK-TERM-A - the desktop terminal's verbs: ONE list for the More menu's rows, the title bar's icon
// toolbar and the Icon guide. Plain data (no JSX), so a unit test can compare the menu's order with
// the phone More sheet's rows and a styling change cannot reorder a menu, move an icon to another
// group or let the guide drift from the bar. `TerminalPanel` maps each id to its handler and state;
// this file knows no state.
//
// A verb with a `bar` place is ALSO an icon button of the title bar: which group it sits in, how long
// it is kept when the bar runs out of room, and what the Icon guide says about it. The menu keeps
// every verb as a labelled row whatever the bar shows, so nothing is reachable only through an icon.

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

/** The bar's groups, left to right. A thin rule separates two groups that both show something. */
export type BarGroup = "view" | "grid" | "tools" | "window" | "end" | "tail";

export const BAR_GROUPS: readonly { id: BarGroup; label: string }[] = [
  { id: "view", label: "View" },
  { id: "grid", label: "Grid" },
  { id: "tools", label: "Tools" },
  { id: "window", label: "Window" },
  { id: "end", label: "End" },
  { id: "tail", label: "Menu and close" },
];

export interface BarPlace {
  group: BarGroup;
  /**
   * How long the icon is kept when the bar is too narrow: 0 is never folded into More; among the
   * others the HIGHEST number folds first and 1 folds last.
   */
  keep: number;
  /**
   * For an icon whose `keep` is 0: whether it folds at all, once every other icon has and the bar's
   * labels are gone and its name is at its floor. The HIGHEST number folds first; absent, it never
   * folds (More and Close).
   */
  last?: number;
  /** One line for the Icon guide. */
  what: string;
  /** The button's test id when it is not `kb-term-bar-<id>` (the ids older tests and specs already use). */
  testId?: string;
  /** A toggle that is ON wears another name and icon (Exit full screen). */
  on?: { label: string; icon: IconName; what: string };
}

export interface MoreVerb {
  id: MoreVerbId;
  label: string;
  icon: IconName;
  tone?: "danger";
  bar?: BarPlace;
}

/** The menu's groups, top to bottom. End is alone in the last group, after a rule. */
export const VERBS_GROUP: readonly MoreVerb[] = [
  {
    id: "conversation",
    label: "Conversation",
    icon: "Comment",
    bar: { group: "view", keep: 4, what: "Read the session as a conversation over the terminal." },
  },
  {
    id: "raw",
    label: "Raw terminal",
    icon: "Prompt",
    bar: { group: "view", keep: 5, what: "Keep the plain terminal: the conversation view stays closed." },
  },
  {
    id: "fit",
    label: "Fit to window",
    icon: "FitWindow",
    bar: { group: "grid", keep: 1, what: "Size the terminal's grid to this window.", testId: "kb-term-fit" },
  },
  {
    id: "release",
    label: "Release grid",
    icon: "Swap",
    bar: { group: "grid", keep: 6, what: "Hand the grid's size back to the local terminal.", testId: "kb-term-release" },
  },
  {
    id: "commands",
    label: "Commands",
    icon: "Commands",
    bar: { group: "tools", keep: 2, what: "Send a saved command or prompt.", testId: "kb-term-commands-btn" },
  },
  {
    id: "find",
    label: "Find",
    icon: "Search",
    bar: { group: "tools", keep: 3, what: "Search the terminal's scrollback.", testId: "kb-term-find-toggle" },
  },
  {
    id: "expand",
    label: "Expand output",
    icon: "Unfold",
    bar: { group: "tools", keep: 7, what: "Ask the agent to unfold its collapsed output." },
  },
  {
    id: "fullscreen",
    label: "Full screen",
    icon: "Expand",
    bar: {
      group: "window",
      keep: 0,
      last: 2,
      what: "Fill the screen with the terminal.",
      testId: "kb-term-fullscreen",
      on: { label: "Exit full screen", icon: "Collapse", what: "Return the terminal to the page." },
    },
  },
];

/** Under the "View" heading. Menu only: settings and help, not actions. */
export const VIEW_GROUP: readonly MoreVerb[] = [
  { id: "screenReader", label: "Screen reader mode", icon: "Eye" },
  { id: "readouts", label: "Readouts", icon: "Info" },
  { id: "guide", label: "Icon guide", icon: "Info" },
];

export const END_VERB: MoreVerb = {
  id: "end",
  label: "End",
  icon: "Stop",
  tone: "danger",
  bar: { group: "end", keep: 8, what: "End the session, or remove an ended one. Asks first." },
};

/** Every verb in menu order. */
export const MORE_VERBS: readonly MoreVerb[] = [...VERBS_GROUP, ...VIEW_GROUP, END_VERB];

export const MORE_VERB_IDS: readonly MoreVerbId[] = MORE_VERBS.map((v) => v.id);

/** The words the End row wears: a dead or stale terminal is removed, a live one is ended. */
export function endLabel(remove: boolean): string {
  return remove ? "Remove" : "End";
}

/** The bar's icons that are not menu rows: they are drawn by the host, the shell or the header itself. */
export type BarOnlyId = "terminals" | "panels" | "more" | "close";
export type BarVerbId = MoreVerbId | BarOnlyId;

export interface BarVerb {
  id: BarVerbId;
  label: string;
  icon: IconName;
  tone?: "danger";
  bar: BarPlace;
}

const BAR_ONLY: readonly BarVerb[] = [
  {
    id: "terminals",
    label: "Terminals",
    icon: "TerminalHub",
    bar: { group: "tools", keep: 0, last: 3, what: "Switch to another terminal. The number counts the live ones." },
  },
  { id: "panels", label: "Panels", icon: "Panel", bar: { group: "window", keep: 0, last: 1, what: "Show or hide the panels beside the terminal." } },
  { id: "more", label: "More", icon: "More", bar: { group: "tail", keep: 0, what: "Every action by name, the view settings and this guide." } },
  { id: "close", label: "Close", icon: "X", bar: { group: "tail", keep: 0, what: "Leave the terminal. It keeps running." } },
];

/** The bar, left to right. Every id of one group is contiguous, in `BAR_GROUPS` order. */
const BAR_ORDER: readonly BarVerbId[] = [
  "conversation",
  "raw",
  "fit",
  "release",
  "commands",
  "terminals",
  "find",
  "expand",
  "fullscreen",
  "panels",
  "end",
  "more",
  "close",
];

function placed(v: MoreVerb | BarVerb): v is BarVerb {
  return v.bar !== undefined;
}

/** Every icon the title bar can show, in bar order. */
export const BAR_VERBS: readonly BarVerb[] = BAR_ORDER.map((id) => {
  const v = [...MORE_VERBS, ...BAR_ONLY].find((x) => x.id === id);
  if (v === undefined || !placed(v)) throw new Error(`moreVerbs: ${id} has no place in the bar`);
  return v;
});

/** The bar verbs of one group, in bar order. */
export function barGroup(group: BarGroup): readonly BarVerb[] {
  return BAR_VERBS.filter((v) => v.bar.group === group);
}

export function barVerb(id: BarVerbId): BarVerb {
  const v = BAR_VERBS.find((x) => x.id === id);
  if (v === undefined) throw new Error(`moreVerbs: ${id} is not a bar verb`);
  return v;
}

/** The test id of a bar button. */
export function barTestId(v: BarVerb): string {
  return v.bar.testId ?? `kb-term-bar-${v.id}`;
}

/**
 * The Icon guide: one row per icon the bar can show, by the words the buttons' accessible names use.
 * Derived from the bar's own list, so the two cannot drift.
 */
export const BAR_GUIDE: readonly { icon: IconName; name: string; what: string }[] = BAR_VERBS.flatMap((v) => [
  { icon: v.icon, name: v.label, what: v.bar.what },
  ...(v.bar.on ? [{ icon: v.bar.on.icon, name: v.bar.on.label, what: v.bar.on.what }] : []),
]);
