// TERMUI — the four handlers a row, tab or rail mark spreads to become a peek
// trigger. The hook only talks to peekControl: it renders nothing and fetches
// nothing (the first request warms the panel chunk, nothing else). It is inert
// where a hover preview makes no sense: no terminal, disabled by the owner, a
// terminal that is one of two in sight on the page, a device without hover, the
// phone layout.

import { useEffect, useMemo, type FocusEvent, type PointerEvent } from "react";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { prefetchTerminalPanel } from "../prefetchPanel";
import { useInSight } from "../split/splitPage";
import { cancelPeek, requestPeek, type PeekSide } from "./peekControl";

export interface PeekTriggerProps {
  onPointerEnter: (e: PointerEvent<HTMLElement>) => void;
  onPointerLeave: () => void;
  onFocus: (e: FocusEvent<HTMLElement>) => void;
  onBlur: () => void;
}

const nothing = (): void => undefined;
const INERT: PeekTriggerProps = { onPointerEnter: nothing, onPointerLeave: nothing, onFocus: nothing, onBlur: nothing };

export function usePeekTrigger(
  termId: string | null,
  opts?: { disabled?: boolean; side?: PeekSide },
): PeekTriggerProps {
  const phone = usePhonePanel();
  const inSight = useInSight(termId);
  const id = termId === null || opts?.disabled === true || inSight || phone ? null : termId;
  const side = opts?.side ?? "right";

  // A trigger that unmounts, is disabled or changes terminal under the pointer
  // gets no leave event: its card must not outlive it.
  useEffect(() => {
    if (id === null) return;
    return () => cancelPeek(id);
  }, [id]);

  return useMemo(() => {
    if (id === null) return INERT;
    const show = (el: HTMLElement): void => {
      // Read at event time: a hybrid device can gain or lose hover.
      if (typeof window.matchMedia === "function" && window.matchMedia("(hover: none)").matches) return;
      prefetchTerminalPanel();
      requestPeek(id, el.getBoundingClientRect(), side, el);
    };
    return {
      onPointerEnter: (e) => {
        if (e.pointerType !== "touch") show(e.currentTarget);
      },
      onPointerLeave: () => cancelPeek(id),
      // Keyboard focus only: a click also focuses, and must not open a card.
      onFocus: (e) => {
        if (e.currentTarget.matches(":focus-visible")) show(e.currentTarget);
      },
      onBlur: () => cancelPeek(id),
    };
  }, [id, side]);
}
