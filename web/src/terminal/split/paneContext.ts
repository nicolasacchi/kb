// What is inside a pane asks here what its pane is to the page. A terminal alone on its page is the active
// one, always.
//
//   active  with two terminals on the page the shortcuts that listen on the window act for one of them.
//   alone   only a terminal alone on the page takes the phone layout. A window that shrinks to a phone's
//           width tells every panel by itself, each at its own moment: the page takes one of the two away
//           first, so there are never two full-screen sheets, each with a history entry of its own.

import { createContext, useContext } from "react";

export interface PaneRole {
  readonly active: boolean;
  readonly alone: boolean;
}

const ONLY: PaneRole = { active: true, alone: true };
const ACTIVE: PaneRole = { active: true, alone: false };
const OTHER: PaneRole = { active: false, alone: false };

/** The role as a value that keeps its identity. */
export const paneRole = (active: boolean, alone: boolean): PaneRole => (alone ? ONLY : active ? ACTIVE : OTHER);

export const PaneContext = createContext<PaneRole>(ONLY);

export function useIsActivePane(): boolean {
  return useContext(PaneContext).active;
}

export function useIsOnlyPane(): boolean {
  return useContext(PaneContext).alone;
}
