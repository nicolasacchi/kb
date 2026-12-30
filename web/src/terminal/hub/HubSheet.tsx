// PHUIHUB — the one bottom sheet the phone hub, its row menu and the terminal
// switcher share. It wraps the shared `Sheet` and gives it Back where the
// platform has no CloseWatcher (Safari, iOS), through `useSheetHistory`. On the
// Terminals page it owns ONE history entry while it is open, so the edge swipe
// closes the sheet instead of leaving the page. Over a terminal, whose sheet has
// that entry already, it is a layer: Back closes it and the terminal stays.
// Mount it only while the sheet is open (it is always active).
//
// `dismiss(after)` is the one way out: it closes the sheet and then runs `after`
// (a navigation, a focus move) once the sheet's own entry is gone. As a layer it
// has none and moves no history: an `after` that leaves the terminal's page goes
// through `offSheetEntry`.

import { useRef, type ReactNode } from "react";
import { Sheet } from "@kb/ui/Sheet";
import { useSheetHistory } from "../phone/useSheetHistory";

export type HubSheetApi = {
  /** Close the sheet, then run `after` (if any). Safe to call twice. */
  dismiss: (after?: () => void) => void;
};

export type HubSheetProps = {
  title: string;
  /** Called once the sheet is closed, by any route (scrim, Esc, Back, dismiss). */
  onClose: () => void;
  id: string;
  /** Keep the title as the accessible name only (the body carries its own header). */
  titleHidden?: boolean;
  children: ReactNode | ((api: HubSheetApi) => ReactNode);
};

export function HubSheet({ title, onClose, id, titleHidden = false, children }: HubSheetProps) {
  const after = useRef<(() => void) | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  const finish = (): void => {
    const run = after.current;
    after.current = null;
    closeRef.current();
    run?.();
  };
  const pop = useSheetHistory(true, finish);
  const dismiss = (next?: () => void): void => {
    if (next) after.current = next;
    if (!pop()) finish();
  };
  return (
    <Sheet
      open
      detent="peek"
      // The sheet is as tall as its content (see the id rules in terminalsHubPhone.css); a
      // drag can only close it.
      onDetentChange={() => {}}
      onClose={() => dismiss()}
      title={title}
      titleHidden={titleHidden}
      peek="50vh"
      full="50vh"
      id={id}
    >
      {typeof children === "function" ? children({ dismiss }) : children}
    </Sheet>
  );
}
