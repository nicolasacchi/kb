// SIDEARROWS on the page of a terminal: what the two keys say when they go nowhere, and the browser's Back and Forward.

import { useEffect } from "react";
import { dismissToast, toast } from "../../lib/toast";
import { inDialog } from "../barFocus";
import { isMacLike } from "../links";
import { sideArrowOf } from "./sideArrows";

export const NOWHERE = {
  needs: "No other terminal needs you.",
  back: "No earlier terminal to go back to.",
  unread: "The list of terminals is not here yet.",
} as const;

let said = 0;
/** The key had nowhere to go. One line at a time, however often it is pressed. */
export function sayNowhere(why: keyof typeof NOWHERE): void {
  if (said !== 0) dismissToast(said);
  said = toast.info(NOWHERE[why]);
}

/**
 * The page of a terminal keeps the browser's own Back and Forward off these two keys, also where they change no
 * terminal: in a dialog, and while the page has none yet. In a dialog on a Mac they are the word keys of a text field,
 * and no Back.
 */
export function useNoBrowserBack(on: boolean): void {
  useEffect(() => {
    if (!on) return;
    const onKey = (e: KeyboardEvent): void => {
      if (sideArrowOf(e) === null || (inDialog(e.target) && isMacLike(navigator))) return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [on]);
}
