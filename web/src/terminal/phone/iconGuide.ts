// PHUI-TERM - the Icon guide: every icon-only control of the phone panel and what it is called. The same words
// are the controls' `aria-label`s, so the guide and a long press agree. Plain data (no glyphs).

import type { MoreIconName } from "./moreItem";

export interface GuideEntry {
  icon: MoreIconName;
  name: string;
  what: string;
  /** The entry names the title bar's reading slot: which of the two it is depends on the terminal. */
  slot?: ReadingSlot;
}

/** What the title bar's reading slot holds: the conversation where there is one, else Read mode. */
export type ReadingSlot = "conversation" | "read";

export const ICON_GUIDE: readonly GuideEntry[] = [
  { icon: "TerminalHub", name: "Terminals", what: "Switch to another terminal." },
  { icon: "Comment", name: "Conversation", what: "Read the session as a conversation. The prompt stays under it.", slot: "conversation" },
  { icon: "BookOpen", name: "Read mode", what: "Read and select the terminal text.", slot: "read" },
  { icon: "More", name: "More", what: "Grid, text size, panels, commands, full screen and End." },
  { icon: "Panel", name: "Panels", what: "Open the terminal's panels: Now, Files, Board and more." },
  { icon: "ChevDown", name: "Hide panel", what: "Close the panel. The terminal keeps running." },
  { icon: "Keyboard", name: "Type directly in the terminal", what: "Type into the terminal with the phone keyboard." },
  { icon: "ArrowLeft", name: "Left", what: "Arrow keys." },
  { icon: "Backspace", name: "Backspace", what: "Delete the character before the cursor." },
  { icon: "Enter", name: "Enter", what: "Press Enter." },
  { icon: "Pen", name: "Write a long message", what: "Open the long message box." },
  { icon: "Paperclip", name: "Attach files", what: "Upload files and put them on the prompt." },
  { icon: "Send", name: "Send", what: "Send the message, or a quick reply." },
  { icon: "X", name: "Close", what: "Close a sheet." },
];

/** The guide of one terminal: the bar's reading slot is listed as the icon it holds there, Panels only where there are any. */
export function phoneIconGuide(slot: ReadingSlot, panels: boolean): readonly GuideEntry[] {
  return ICON_GUIDE.filter((g) => (g.slot === undefined || g.slot === slot) && (panels || g.icon !== "Panel"));
}
