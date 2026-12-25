import { useEffect, useRef } from "react";

/// While `open`, remember where the keyboard was, and put it back on close. The
/// desktop drawers of the board stay in the page while hidden, so nothing else
/// does it; on a phone the shared Sheet does (pass `false` there).
export function useReturnFocus(open: boolean): void {
  const from = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (!open) return;
    const at = document.activeElement;
    from.current = at instanceof HTMLElement && at !== document.body ? at : null;
    return () => {
      if (from.current?.isConnected) from.current.focus();
      from.current = null;
    };
  }, [open]);
}
