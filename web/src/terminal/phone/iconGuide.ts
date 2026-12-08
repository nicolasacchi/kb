// PHUI-TERM - the Icon guide: every icon-only control of the phone panel and what it is called. The same words
// are the controls' `aria-label`s, so the guide and a long press agree. Plain data (no glyphs).

import type { MoreIconName } from "./moreItem";

export interface GuideEntry {
  icon: MoreIconName;
  name: string;
  what: string;
}

export const ICON_GUIDE: readonly GuideEntry[] = [
  { icon: "TerminalHub", name: "Terminals", what: "Switch to another terminal." },
  { icon: "BookOpen", name: "Read mode", what: "Read and select the terminal text." },
  { icon: "More", name: "More", what: "Grid, font size, commands, full screen and End." },
  { icon: "ChevDown", name: "Hide panel", what: "Close the panel. The terminal keeps running." },
  { icon: "Keyboard", name: "Type directly in the terminal", what: "Type into the terminal with the phone keyboard." },
  { icon: "ArrowLeft", name: "Left", what: "Arrow keys." },
  { icon: "Backspace", name: "Backspace", what: "Delete the character before the cursor." },
  { icon: "Enter", name: "Enter", what: "Press Enter." },
  { icon: "Pen", name: "Write a long message", what: "Open the long message box." },
  { icon: "Paperclip", name: "Attach a picture", what: "Send a picture to the session." },
  { icon: "Send", name: "Send", what: "Send the message, or a quick reply." },
  { icon: "X", name: "Close", what: "Close a sheet." },
];
