// SCROLLPIN - the React seams over terminalScrollLock + termWheel.

import { useEffect, type RefObject } from "react";
import { acquireShellScrollLock } from "./terminalScrollLock";
import { registerWheelPanel, shouldBlockTouch, type WheelTerm } from "./termWheel";

/** Pin the page while `shell` is mounted (document + the routed view). */
export function useTerminalScrollLock(shell: RefObject<HTMLElement | null>): void {
  useEffect(() => {
    const el = shell.current;
    if (!el) return;
    return acquireShellScrollLock(el);
  }, [shell]);
}

/** Route wheel events over `panel`'s shell to its terminal while mounted. */
export function useWheelRouting(panel: HTMLElement | null, getTerm: () => WheelTerm | null): void {
  useEffect(() => {
    if (!panel) return;
    const scope = panel.closest<HTMLElement>(".kb-termshell") ?? panel;
    return registerWheelPanel({ el: panel, scope, term: getTerm });
  }, [panel, getTerm]);
}

/** Phone: cancel chrome drags (non-passive touchmove) so the page never moves. */
export function useTouchGuard(root: HTMLElement | null): void {
  useEffect(() => {
    if (!root) return;
    let block = false;
    const start = (e: TouchEvent): void => {
      block = e.touches.length === 1 && shouldBlockTouch(e.target instanceof Element ? e.target : null, root);
    };
    const move = (e: TouchEvent): void => {
      if (block && e.cancelable) e.preventDefault();
    };
    const end = (): void => {
      block = false;
    };
    root.addEventListener("touchstart", start, { passive: true });
    root.addEventListener("touchmove", move, { passive: false });
    root.addEventListener("touchend", end, { passive: true });
    root.addEventListener("touchcancel", end, { passive: true });
    return () => {
      root.removeEventListener("touchstart", start);
      root.removeEventListener("touchmove", move);
      root.removeEventListener("touchend", end);
      root.removeEventListener("touchcancel", end);
    };
  }, [root]);
}
