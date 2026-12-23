// T14 — the ONLY module that references `./TerminalPanel`.
//
// `TerminalSlot` renders `React.lazy(() => import(...this file))`, so
// this module (and, through its re-export, `./TerminalPanel` and every
// `@xterm/*` package it imports) is fetched only after the user clicks
// "Open terminal". The re-export must stay a plain re-export: wrapping
// `./TerminalPanel` in a second `React.lazy` here makes the slot's
// `lazy()` resolve to a lazy OBJECT rather than the component, and
// React rejects that with error 306 ("Lazy element type must resolve
// to a class or function") — the whole panel then never mounts.

import type { ReactNode } from "react";
import type { MoreItem } from "./phone/moreItem";

export type { MoreItem };

export { TerminalPanel as default } from "./TerminalPanel";

export interface TerminalPanelProps {
  termId: string;
  sid: string;
  harness: string;
  /**
   * The panel asks its host to unmount it: the reader pressed Close, or on a phone Hide or Back.
   * Close also disconnects the terminal; after any other unmount it stays open (`enginePool.ts`).
   * `byFinger`: a finger pressed it, so no other terminal gets the keyboard for it (`focusIntent.ts`).
   */
  onClose?: (byFinger?: boolean) => void;
  /** The program rang the bell while nobody was looking (FUTERMATTN). */
  onBell?: () => void;
  /**
   * BHEAD: controls rendered immediately left of the pane verbs (the command
   * palette button, the terminal switcher). Desktop header only: the phone title
   * bar takes `switcher`, `binding`, `onRequestEnd` and `menuItems` instead.
   */
  headerActions?: ReactNode;
  /** PHUI-TERM, phone only: the terminal switcher node, an icon-only trigger that opens a sheet. */
  switcher?: ReactNode;
  /** PHUI-TERM, phone only: the presumed-binding chip, shown in the title bar's second line. */
  binding?: ReactNode;
  /** PHUI-TERM, phone only: the host's End-with-confirm (More sheet, last row). Absent: no End row. */
  onRequestEnd?: () => void;
  /** DK-TERM-A, desktop: the End row of the More menu says "Remove" (a pane reported dead) instead of "End". */
  endRemove?: boolean;
  /** DK-TERM-A, desktop: the host's End is in flight; the More menu's End row is disabled meanwhile. */
  endPending?: boolean;
  /** Desktop: "Open beside" of the More menu. The host asks which terminal. Absent: no row. */
  onOpenBeside?: () => void;
  /** Desktop, two terminals on the page: "Swap sides" of the More menu. Absent: no row. */
  onSwapSides?: () => void;
  /** PHUI-TERM, phone only: extra rows the host adds to the More sheet. */
  menuItems?: MoreItem[];
  /**
   * BHEAD: text pasted ONCE into the terminal when it first reaches live, via the
   * paste path and without Enter (one trailing newline is stripped). Never
   * re-sent on reconnect, remount or re-render with the same text.
   */
  initialInput?: string;
  /**
   * FUTERMFIT: this terminal was launched from this window just now. Its grid is
   * fitted to the window ONCE, by itself, when the stream first goes live and the
   * terminal really is new (`GridControls.tsx`). Desktop only.
   */
  fitOnOpen?: boolean;
}
