// TERMUI — the app's one peek card. Mounted once in the shell; renders nothing
// until peekControl holds a target, and only then joins the terminal rows (the
// two shared queries the trigger's own surface already holds; no new query, no
// stream). At most one card exists because the store holds at most one target.

import { useEffect, type ReactElement } from "react";
import { createPortal } from "react-dom";
import { useSwitchRows } from "../hub/useSwitchRows";
import { dismissPeek, usePeekTarget, type PeekTarget } from "./peekControl";
import { TermPeekCard } from "./TermPeekCard";

function PeekLayer({ target }: { target: PeekTarget }): ReactElement | null {
  const rows = useSwitchRows();

  // Escape or any press puts the card away. Capture phase, and the event is
  // left alone: the key still reaches the terminal, the press still opens the row.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === "Escape") dismissPeek();
    };
    document.addEventListener("keydown", onKey, true);
    document.addEventListener("pointerdown", dismissPeek, true);
    return () => {
      document.removeEventListener("keydown", onKey, true);
      document.removeEventListener("pointerdown", dismissPeek, true);
    };
  }, []);

  const row = rows.find((r) => r.term.id === target.termId);
  if (row === undefined) return null;
  // Keyed by terminal: moving to another row starts from that terminal's own screen.
  return createPortal(
    <TermPeekCard key={row.term.id} row={row} rect={target.rect} side={target.side} />,
    document.body,
  );
}

export function PeekHost(): ReactElement | null {
  const target = usePeekTarget();
  return target === null ? null : <PeekLayer target={target} />;
}
