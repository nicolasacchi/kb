// CONVRAIL — what a rail tab needs to know about the terminal it sits beside.
// The registry holds static nodes (no props), so TermShell provides this
// context around both the desktop rail and the phone layer. Pure: no fetching.

import { createContext, useContext } from "react";
import type { RailTabId } from "./registry";

export interface TermRailContextValue {
  termId: string;
  harness: string;
  /** The terminal's bound session id; absent until the first harness beat links it. */
  sid?: string;
  /** True when `sid` is only the server's cwd guess (`session_hint`): read-only, always captioned. */
  presumed?: boolean;
  /** The terminal's own working directory: the project source when the server names none and nothing is verified. */
  cwd?: string;
  /** The project the server names by that directory (`TermBinding.project`). */
  project?: string;
  /** Select a registered rail tab by id (TermShell owns selection and persists it). Absent outside a shell. */
  selectTab?: (id: RailTabId) => void;
  /**
   * Show this tab from anywhere on the page: the full panel on a computer, the panels sheet on the phone. `opener`
   * is the control that was pressed: closing the sheet gives it the focus back, and with the keyboard on it the focus
   * goes to the opened tab. Absent outside a shell.
   */
  openTab?: (id: RailTabId, opener: HTMLElement | null) => void;
  /**
   * PHONEMIN: a paste into the terminal succeeded from inside a rail tab. The phone shell collapses
   * its sheet to the grip so the operator sees the result; the desktop shell never provides it.
   */
  onPasted?: () => void;
  /**
   * Open the panels sheet: a row of the phone More sheet, since the sheet's handle is out of sight while More
   * or the conversation view is open. `opener` gets the focus back when the panels close. Phone shell only.
   */
  openPanels?: (opener: HTMLElement | null) => void;
  /**
   * Open Review changes over the page for this terminal (`changesview/`), of its own folder or of the copy with this
   * id. Absent where the page has no place for it.
   */
  openReview?: (termId: string, copy?: string) => void;
  /** Open the Conversation tab on the pending request of terminal `termId` (the bar of a pane asks for its own). Absent outside a shell. */
  jumpToPending?: (termId?: string) => void;
  /**
   * DK-TERM-A: the desktop shell has no bar of its own; the panel's title bar draws the "Hide panels" /
   * "Show panels" toggle from this. Provided ONLY by a desktop shell that hosts the toolbar in the header
   * (`toolbarInHeader`), never by a phone panel, so a toggle exists in exactly one place or nowhere.
   */
  railToggle?: { open: boolean; toggle: () => void; controlsId: string };
}

export const TermRailContext = createContext<TermRailContextValue>({ termId: "", harness: "" });

export function useTermRail(): TermRailContextValue {
  return useContext(TermRailContext);
}
