// PH2-0A - the verb-to-icon registry. One icon per verb: a surface looks its icon up here and never picks
// its own, so the same glyph never means two things. Where one icon is genuinely shared by several verbs
// (`SHARED_WITH_WORD`), the control that uses it carries a visible word as well.
//
// The registry only names icons; it draws nothing and imports no component, so it is safe in node tests.

import type { Icon } from "./icons";

export type IconName = keyof typeof Icon;

export const ICON_VERBS = {
  // New glyphs of this round.
  filter: "Filter",
  sort: "Sort",
  repoHome: "Home",
  privateOn: "Lock",
  privateOff: "Unlock",
  tags: "Tag",
  reply: "Reply",
  quote: "Quote",
  listBullet: "ListBullet",
  listOrdered: "ListOrdered",
  callout: "Callout",
  wrapLines: "Wrap",
  datePicker: "Calendar",
  archive: "Archive",
  question: "Question",
  contents: "Contents",
  readerTools: "Tools",
  libraryDensity: "Density",
  composerFormat: "Format",
  savedQueries: "Bookmark",
  slateMark: "Flag",
  // DK-U0a desktop verbs.
  hideFromIndex: "EyeOff",
  undo: "Undo",
  panelLeft: "PanelLeft",
  reviewTour: "Route",
  workThis: "Target",
  snapshot: "Camera",
  // TERMUI terminal title bar verbs.
  fitToWindow: "FitWindow",
  expandOutput: "Unfold",
  commandPalette: "Commands",
  textSmaller: "TextSmaller",
  textLarger: "TextLarger",
  // Existing glyphs, reused and never re-drawn.
  edit: "Pen",
  resolve: "Check",
  save: "Check",
  approve: "Check",
  confirm: "Check",
  dismiss: "X",
  remove: "Trash",
  pin: "Pin",
  more: "More",
  add: "Plus",
  back: "ArrowLeft",
  previous: "ArrowUp",
  next: "ArrowDown",
  share: "Share",
  lineage: "Branch",
  provenance: "Anchor",
  promote: "Arrow",
  submit: "Arrow",
  forward: "Arrow",
  fork: "Fork",
  foldRun: "Layers",
  starred: "Star",
  readState: "Eye",
  time: "Clock",
  history: "History",
  sidePanel: "Panel",
  readingMode: "Type",
  themeLight: "Sun",
  themeDark: "Moon",
  themeAuto: "Contrast",
  send: "Send",
  upload: "Upload",
  reload: "Refresh",
  openInTerminal: "TerminalHub",
  shell: "Terminal",
  offline: "Warn",
  finding: "Warn",
  changesRequested: "Warn",
  comments: "Comment",
  // Section-4 verbs (PH2-0A fix round): every verb the spec names has one icon here, so no unit picks its own.
  search: "Search",
  copy: "Copy",
  expand: "Expand",
  collapse: "Collapse",
  attach: "Paperclip",
  play: "Play",
  openInReader: "OpenInReader",
  info: "Info",
  inbox: "Inbox",
  group: "Folder",
  file: "File",
  hot: "Flame",
  menu: "List",
  disclose: "Chevron",
  discloseDown: "ChevDown",
} as const satisfies Record<string, IconName>;

export type IconVerb = keyof typeof ICON_VERBS;

/** The icons that may stand for several verbs, with exactly the verbs allowed to share each. A control that
 *  uses the icon for any of these carries a visible word next to it. */
export const SHARED_WITH_WORD: Readonly<Partial<Record<IconName, readonly IconVerb[]>>> = {
  Check: ["resolve", "save", "approve", "confirm"],
  Warn: ["offline", "finding", "changesRequested"],
  Arrow: ["promote", "submit", "forward"],
};

/** The icon a verb uses. */
export function iconFor(verb: IconVerb): IconName {
  return ICON_VERBS[verb];
}
