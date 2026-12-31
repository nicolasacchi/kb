// DK-TERM-A - the desktop terminal's verbs: ONE list for the More menu's rows, the title bar's icon
// toolbar and the Icon guide. Plain data (no JSX), so a unit test can compare the menu's order with
// the phone More sheet's rows and a styling change cannot reorder a menu, move an icon to another
// group or let the guide drift from the bar. `TerminalPanel` maps each id to its handler and state;
// this file knows no state.
//
// A verb with a `bar` place is ALSO an icon button of the title bar: which group it sits in, how long
// it is kept when the bar runs out of room, and what the Icon guide says about it. The menu keeps
// every verb as a labelled row whatever the bar shows, so nothing is reachable only through an icon.
//
// In full screen the bar is SLIM: only the verbs with a `full` place are in it, in `SLIM_GROUPS` order, and
// every other one is folded into More from the start (`TermHeader`). Close, which has no row while its icon
// is always there, has one then (`CLOSE_VERB`), and `HIDE_BAR_VERB` is offered.

import type { IconName } from "@kb/ui/iconVerbs";
import { FROM_EARLIER, SWITCH } from "./ways/waysModel";

export type MoreVerbId =
  | "conversation"
  | "conversationOnly"
  | "fit"
  | "release"
  | "fontDown"
  | "fontUp"
  | "fontReset"
  | "commands"
  | "model"
  | "find"
  | "attach"
  | "expand"
  | "fullscreen"
  | "fullscreenWhole"
  | "hideBar"
  | "fromEarlier"
  | "toEarlier"
  | "moveGroup"
  | "beside"
  | "swapSides"
  | "openAs"
  | "colours"
  | "screenReader"
  | "readouts"
  | "guide"
  | "close"
  | "end";

/** The bar's groups, left to right. A thin rule separates two groups that both show something. */
export type BarGroup = "view" | "grid" | "text" | "tools" | "window" | "end" | "tail";

export const BAR_GROUPS: readonly { id: BarGroup; label: string }[] = [
  { id: "view", label: "View" },
  { id: "grid", label: "Grid" },
  { id: "text", label: "Text" },
  { id: "tools", label: "Tools" },
  { id: "window", label: "Window" },
  { id: "end", label: "End" },
  { id: "tail", label: "Menu and close" },
];

/** The slim bar's groups, left to right: the way out stands last, in the corner. */
export const SLIM_GROUPS: readonly BarGroup[] = ["view", "tools", "tail", "window"];

export interface BarPlace {
  group: BarGroup;
  /**
   * How long the icon is kept when the bar is too narrow: 0 is never folded into More; among the
   * others the HIGHEST number folds first and 1 folds last.
   */
  keep: number;
  /**
   * Icons that only make sense side by side (the two text sizes) name one unit and share one `keep`:
   * they fold in the same step, never one without the other.
   */
  unit?: string;
  /**
   * For an icon whose `keep` is 0: whether it folds at all, once every other icon has and the bar's
   * labels are gone and its name is at its floor. The HIGHEST number folds first (Conversation, the
   * switcher, Full screen, Panels); absent, it never folds (More and Close).
   */
  last?: number;
  /** The icon stays in the slim bar of full screen, with its own `keep` and `last` there. Absent: it is only a row of More then. */
  full?: { keep: number; last?: number };
  /** One line for the Icon guide. */
  what: string;
  /** What the button's tooltip adds to its name when the panel gives no hint of its own. */
  hint?: string;
  /** The button's test id when it is not `kb-term-bar-<id>` (the ids older tests and specs already use). */
  testId?: string;
  /** A toggle that is ON wears another name and icon, and may say a word beside it (Exit full screen). */
  on?: { label: string; icon: IconName; what: string; word?: string };
}

export interface MoreVerb {
  id: MoreVerbId;
  label: string;
  icon: IconName;
  tone?: "danger";
  bar?: BarPlace;
}

/** What the Conversation icon does, for its tooltip and its line of the Icon guide. */
const READER_WHAT = "Read the session as a conversation. The prompt stays under it.";

/** The menu's groups, top to bottom. End is alone in the last group, after a rule. */
export const VERBS_GROUP: readonly MoreVerb[] = [
  {
    id: "conversation",
    label: "Conversation",
    icon: "Comment",
    // The reader's main door. It is not one of the icons that fold while the text keeps its room:
    // it stays through all of them, through a Fit held for attention, the labels and the name's
    // give, and is the first of the last ones to go, before the switcher.
    bar: { group: "view", keep: 0, last: 4, full: { keep: 0, last: 2 }, what: READER_WHAT, hint: READER_WHAT },
  },
  {
    id: "fit",
    label: "Fit to window",
    icon: "FitWindow",
    bar: { group: "grid", keep: 2, what: "Size the terminal's grid to this window.", testId: "kb-term-fit" },
  },
  {
    id: "release",
    label: "Release grid",
    icon: "Swap",
    bar: { group: "grid", keep: 6, what: "Hand the grid's size back to the local terminal.", testId: "kb-term-release" },
  },
  {
    id: "fontDown",
    label: "Smaller text",
    icon: "TextSmaller",
    bar: { group: "text", keep: 5, unit: "text", what: "Make the terminal's text one step smaller. The grid follows the window." },
  },
  {
    id: "fontUp",
    label: "Larger text",
    icon: "TextLarger",
    bar: { group: "text", keep: 5, unit: "text", what: "Make the terminal's text one step larger. The grid follows the window." },
  },
  {
    id: "commands",
    label: "Commands",
    icon: "Commands",
    bar: { group: "tools", keep: 3, what: "Send a saved command or prompt.", testId: "kb-term-commands-btn" },
  },
  {
    id: "find",
    label: "Find",
    icon: "Search",
    bar: { group: "tools", keep: 4, full: { keep: 1 }, what: "Search the terminal's scrollback.", testId: "kb-term-find-toggle" },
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
      full: { keep: 0 },
      what: "Fill the screen with the terminal.",
      testId: "kb-term-fullscreen",
      on: { label: "Exit full screen", icon: "Collapse", what: "Return the terminal to the page.", word: "Exit" },
    },
  },
];

/**
 * After Full screen, desktop only and menu only: a second terminal on the page, and with two of them their
 * sides. They are rare enough to have no icon in the bar.
 */
export const SPLIT_GROUP: readonly MoreVerb[] = [
  { id: "beside", label: "Open beside", icon: "SplitView" },
  { id: "swapSides", label: "Swap sides", icon: "Swap" },
];

/**
 * Menu only, right after Conversation, and only where the terminal has a verified session to show: the same
 * conversation over the whole pane, with the terminal left (it stays open like any terminal one leaves).
 */
export const CONVERSATION_ONLY_VERB: MoreVerb = { id: "conversationOnly", label: "Conversation without the terminal", icon: "Comment" };

/** Under the "View" heading. Menu only: settings and help, not actions. */
export const VIEW_GROUP: readonly MoreVerb[] = [
  { id: "openAs", label: "Open agents as a conversation", icon: "Comment" },
  { id: "colours", label: "Colours", icon: "Contrast" },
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

/** A row of the menu only, after the two text sizes, and only while the size is not the default one. */
export const FONT_RESET_VERB: MoreVerb = { id: "fontReset", label: "Default text size", icon: "Type" };

/** Menu only, after Commands: the model in the title bar is its button there, where the bar has room for it. */
export const MODEL_VERB: MoreVerb = { id: "model", label: "Change model", icon: "Swap" };

/** Menu only, after Upload files, for Claude Code and omp: the last messages, to try another way from one or to go back to it. */
export const FROM_EARLIER_VERB: MoreVerb = { id: "fromEarlier", label: FROM_EARLIER, icon: "Fork" };
/** After that, while the terminal went back and the earlier way is there. */
export const TO_EARLIER_VERB: MoreVerb = { id: "toEarlier", label: SWITCH, icon: "Undo" };

/** Menu only, before Open beside, and only for a daemon that has groups: where the terminal stands in the lists. */
export const MOVE_GROUP_VERB: MoreVerb = { id: "moveGroup", label: "Move to group\u2026", icon: "Group" };

/** Menu only, after Full screen: the whole page, with the side panels. Only where the browser can hold Escape. */
export const WHOLE_FULLSCREEN_VERB: MoreVerb = { id: "fullscreenWhole", label: "Full screen with the panels", icon: "PanelLeft" };
export const WHOLE_FULLSCREEN_OFF = "Exit full screen";

/** A setting, menu only, and only in full screen: the bar is out of the way until it is asked for (`barHide.ts`). */
export const HIDE_BAR_VERB: MoreVerb = { id: "hideBar", label: "Hide bar", icon: "EyeOff" };

/** Close: an icon of the bar, and in full screen, where the slim bar has none, a row before End. */
export const CLOSE_VERB: MoreVerb = {
  id: "close",
  label: "Close",
  icon: "X",
  bar: { group: "tail", keep: 0, what: "Leave the terminal. It keeps running." },
};

/** Menu only, after Find: choose files, which are uploaded and written on the prompt. */
export const ATTACH_VERB: MoreVerb = { id: "attach", label: "Upload files", icon: "Paperclip" };

/** The rows that are no icon of the bar, by the verb they follow. */
const FOLLOWS: Partial<Record<MoreVerbId, readonly MoreVerb[]>> = {
  conversation: [CONVERSATION_ONLY_VERB],
  fontUp: [FONT_RESET_VERB],
  commands: [MODEL_VERB],
  fullscreen: [WHOLE_FULLSCREEN_VERB, HIDE_BAR_VERB],
  find: [ATTACH_VERB, FROM_EARLIER_VERB, TO_EARLIER_VERB],
};

/** Every verb in menu order. */
export const MORE_VERBS: readonly MoreVerb[] = [
  ...VERBS_GROUP.flatMap((v) => [v, ...(FOLLOWS[v.id] ?? [])]),
  MOVE_GROUP_VERB,
  ...SPLIT_GROUP,
  ...VIEW_GROUP,
  CLOSE_VERB,
  END_VERB,
];

export const MORE_VERB_IDS: readonly MoreVerbId[] = MORE_VERBS.map((v) => v.id);

/** The words the Colours row wears: what the terminal is drawn in now. Pressing it draws the terminal in the other. */
export function coloursLabel(kind: "light" | "dark"): string {
  return `Colours: ${kind}`;
}

/** The words the End row wears: a dead pane or a stale row is removed (reap-only); a live terminal is ended. */
export function endLabel(remove: boolean): string {
  return remove ? "Remove" : "End";
}

/** The bar's icons that are not menu rows: they are drawn by the host, the shell or the header itself. */
export type BarOnlyId = "terminals" | "panels" | "more";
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
    bar: { group: "tools", keep: 0, last: 3, full: { keep: 0, last: 1 }, what: "Switch to another terminal. The number counts the live ones; in full screen, the ones that wait for you." },
  },
  { id: "panels", label: "Panels", icon: "Panel", bar: { group: "window", keep: 0, last: 1, what: "Show or hide the panels beside the terminal." } },
  { id: "more", label: "More", icon: "More", bar: { group: "tail", keep: 0, full: { keep: 0 }, what: "Every action by name, the view settings and this guide." } },
];

/** The bar, left to right. Every id of one group is contiguous, in `BAR_GROUPS` order. */
const BAR_ORDER: readonly BarVerbId[] = [
  "conversation",
  "fit",
  "release",
  "fontDown",
  "fontUp",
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

const SLIM_ORDER: readonly { id: BarGroup; label: string }[] = [
  ...SLIM_GROUPS.map((id) => BAR_GROUPS.find((g) => g.id === id) as { id: BarGroup; label: string }),
  ...BAR_GROUPS.filter((g) => !SLIM_GROUPS.includes(g.id)),
];

/**
 * The groups of the bar, left to right: in full screen the slim bar's first. The others have nothing to show
 * there, but they are listed: an icon of theirs that has the focus as full screen begins must still be in the
 * page when the header folds it, or the focus is lost before More can take it.
 */
export function barGroups(slim: boolean): readonly { id: BarGroup; label: string }[] {
  return slim ? SLIM_ORDER : BAR_GROUPS;
}

/** The verbs the slim bar of full screen does not show: they are rows of More there, in bar order. */
export const SLIM_AWAY: readonly BarVerbId[] = BAR_VERBS.filter((v) => v.bar.full === undefined).map((v) => v.id);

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
