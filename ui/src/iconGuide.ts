// PH2-0A - the shared Icon guide: one `{icon, name, what}` entry per icon, derived from the verb registry so
// the guide, the registry and the controls' `aria-label`s cannot drift apart. Plain data, no glyphs.

import { ICON_VERBS, type IconName, type IconVerb } from "./iconVerbs";

export interface GuideEntry {
  icon: IconName;
  name: string;
  what: string;
}

/** The word a verb is called by and the one-line meaning. Exhaustive over the registry (a missing verb is a type error). */
export const VERB_TEXT: Record<IconVerb, { name: string; what: string }> = {
  filter: { name: "Filter", what: "Narrow the list." },
  sort: { name: "Sort", what: "Change the order or grouping." },
  repoHome: { name: "Repository home", what: "Open the repository's home page." },
  privateOn: { name: "Private", what: "Make a note private." },
  privateOff: { name: "Public", what: "Make a note public." },
  tags: { name: "Tags", what: "Edit tags." },
  reply: { name: "Reply", what: "Reply, or return to where you came from." },
  quote: { name: "Quote", what: "Quote or cite." },
  listBullet: { name: "Bulleted list", what: "Start a bulleted list." },
  listOrdered: { name: "Numbered list", what: "Start a numbered list." },
  callout: { name: "Callout", what: "Add a callout." },
  wrapLines: { name: "Wrap lines", what: "Wrap long lines." },
  datePicker: { name: "Date", what: "Pick a date or range." },
  archive: { name: "Archive", what: "Archive, or close a review." },
  question: { name: "Question", what: "Ask a question, or see what awaits you." },
  contents: { name: "Contents", what: "Show the table of contents." },
  readerTools: { name: "Reader tools", what: "Open the reader tools." },
  libraryDensity: { name: "Density", what: "Change how many rows fit." },
  composerFormat: { name: "Formatting", what: "Show the formatting toolbar." },
  savedQueries: { name: "Saved queries", what: "Open saved queries." },
  slateMark: { name: "Mark", what: "Flag a post on the board." },
  hideFromIndex: { name: "Hide from index", what: "Exclude this from the search index." },
  undo: { name: "Reopen", what: "Undo, or reopen what was closed." },
  panelLeft: { name: "Left panel", what: "Show or hide the left panel." },
  reviewTour: { name: "Tour", what: "Walk through the review in reading order." },
  workThis: { name: "Work this", what: "Hand this item to an agent." },
  snapshot: { name: "Snapshot", what: "Capture a snapshot." },
  fitToWindow: { name: "Fit to window", what: "Size the content to the window." },
  expandOutput: { name: "Expand output", what: "Unfold output that was collapsed." },
  commandPalette: { name: "Commands", what: "Send a saved command or prompt." },
  textSmaller: { name: "Smaller text", what: "Make the text one step smaller." },
  textLarger: { name: "Larger text", what: "Make the text one step larger." },
  edit: { name: "Edit", what: "Edit in place." },
  resolve: { name: "Resolve", what: "Resolve, save, approve or confirm." },
  save: { name: "Save", what: "Save the change." },
  approve: { name: "Approve", what: "Approve." },
  confirm: { name: "Confirm", what: "Confirm the action." },
  dismiss: { name: "Close", what: "Cancel, remove or close." },
  remove: { name: "Delete", what: "Delete. Asks first." },
  pin: { name: "Pin", what: "Pin or unpin." },
  more: { name: "More", what: "More actions." },
  add: { name: "Add", what: "Create or add one." },
  back: { name: "Back", what: "Go back." },
  previous: { name: "Previous", what: "Previous item, or move up." },
  next: { name: "Next", what: "Next item, or move down." },
  share: { name: "Share", what: "Share." },
  lineage: { name: "Branches", what: "Lineage and branches." },
  provenance: { name: "Provenance", what: "Where this came from." },
  promote: { name: "Promote", what: "Promote, submit or forward." },
  submit: { name: "Submit", what: "Submit." },
  forward: { name: "Forward", what: "Forward." },
  fork: { name: "Fork", what: "Subagents, or duplicate." },
  foldRun: { name: "Fold", what: "Fold a run of messages." },
  starred: { name: "Starred", what: "Star or unstar." },
  readState: { name: "Read state", what: "Read state, or dim read items." },
  time: { name: "Time", what: "Time and recency." },
  history: { name: "History", what: "Show the history." },
  sidePanel: { name: "Side panel", what: "Open the side panel or the threads." },
  readingMode: { name: "Reading mode", what: "Switch to the reading style." },
  themeLight: { name: "Light theme", what: "Use the light theme." },
  themeDark: { name: "Dark theme", what: "Use the dark theme." },
  themeAuto: { name: "System theme", what: "Follow the system theme." },
  send: { name: "Send", what: "Send, or paste." },
  upload: { name: "Upload", what: "Upload a file." },
  reload: { name: "Reload", what: "Reload." },
  openInTerminal: { name: "Open in terminal", what: "Open or continue in a terminal." },
  shell: { name: "Shell", what: "A plain shell." },
  offline: { name: "Offline", what: "Offline, a finding or changes requested." },
  finding: { name: "Finding", what: "A finding." },
  changesRequested: { name: "Changes requested", what: "Changes were requested." },
  comments: { name: "Comments", what: "Open the comments." },
  search: { name: "Search", what: "Search." },
  copy: { name: "Copy", what: "Copy to the clipboard." },
  expand: { name: "Expand", what: "Expand or open full size." },
  collapse: { name: "Collapse", what: "Collapse or shrink." },
  attach: { name: "Attach", what: "Attach a file." },
  play: { name: "Play", what: "Play or replay." },
  openInReader: { name: "Open in reader", what: "Open in the reader." },
  info: { name: "Info", what: "Show details." },
  inbox: { name: "Inbox", what: "Open the inbox." },
  group: { name: "Group", what: "A folder or group." },
  file: { name: "File", what: "A file." },
  hot: { name: "Hot", what: "Marks a hot or busy item." },
  menu: { name: "Menu", what: "Open the menu." },
  disclose: { name: "Disclose", what: "Go in, or show more." },
  discloseDown: { name: "Disclose down", what: "Open a disclosure." },
};

/** One entry per icon, in registry order. An icon shared by several verbs lists their names together. */
export function iconGuide(): GuideEntry[] {
  const out = new Map<IconName, { names: string[]; whats: string[] }>();
  for (const [verb, icon] of Object.entries(ICON_VERBS) as [IconVerb, IconName][]) {
    const t = VERB_TEXT[verb];
    const e = out.get(icon) ?? { names: [], whats: [] };
    if (!e.names.includes(t.name)) e.names.push(t.name);
    if (!e.whats.includes(t.what)) e.whats.push(t.what);
    out.set(icon, e);
  }
  return [...out].map(([icon, e]) => ({ icon, name: e.names.join(" / "), what: e.whats.join(" ") }));
}
