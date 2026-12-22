// TERMUI — the app's one peek card. Mounted once in the shell; renders nothing
// until peekControl holds a target, and only then joins the terminal rows (the
// two shared queries the trigger's own surface already holds; no new query, no
// stream). At most one card exists because the store holds at most one target.

import { useEffect, type ReactElement } from "react";
import { createPortal } from "react-dom";
import { useSwitchRows } from "../hub/useSwitchRows";
import { dismissPeek, hidePeek, movePeek, peekMoved, usePeekTarget, type PeekTarget } from "./peekControl";
import { TermPeekCard } from "./TermPeekCard";

/**
 * After a scroll moved the trigger to `box`: it is still what the operator
 * rests on (pointer or keyboard focus, the two things that open a card) and
 * still in sight, in the viewport and in the scroller that moved it (`clip`;
 * null for the page).
 */
function stillHeld(anchor: Element, box: DOMRect, clip: Element | null): boolean {
  if (!anchor.matches(":hover, :focus-visible")) return false;
  if (box.bottom <= 0 || box.top >= window.innerHeight || box.right <= 0 || box.left >= window.innerWidth) {
    return false;
  }
  if (clip === null) return true;
  const port = clip.getBoundingClientRect();
  return box.bottom > port.top && box.top < port.bottom && box.right > port.left && box.left < port.right;
}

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

  // The anchor box was read when the card appeared. A scroll that can move the
  // trigger (the page's, or a scroller the trigger sits in) may leave the fixed
  // card over it, so the box is read again: ONCE per frame however many scroll
  // events arrive, and never in the handler itself. A box that did not move
  // (the scroll that brought a focused row into view came before the card)
  // changes nothing; one that moved takes the card along while the trigger is
  // still held, and hides it otherwise. Other scrollers are ignored (the open
  // terminal scrolls by itself as output arrives, and so may the card's own
  // content). A request that named no trigger element cannot be followed: any
  // scroll outside the card hides it.
  const anchor = target.anchor;
  useEffect(() => {
    let frame = 0;
    let clip: Element | null = null;
    const onScroll = (e: Event): void => {
      const scrolled = e.target;
      if (!(scrolled instanceof Node)) return;
      if (anchor === undefined) {
        if (!(scrolled instanceof Element && scrolled.closest(".kb-termpeek") !== null)) hidePeek();
        return;
      }
      if (!scrolled.contains(anchor)) return;
      clip = scrolled instanceof Element ? scrolled : null;
      if (frame !== 0) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        const box = anchor.getBoundingClientRect();
        if (!peekMoved(box)) return;
        if (stillHeld(anchor, box, clip)) movePeek(box);
        else hidePeek();
      });
    };
    window.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => {
      window.removeEventListener("scroll", onScroll, { capture: true });
      cancelAnimationFrame(frame);
    };
  }, [anchor]);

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
