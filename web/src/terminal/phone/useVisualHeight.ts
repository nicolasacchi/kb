// The phone panel is laid out from the visual viewport: iOS lays the soft keyboard over the page, and neither
// `100%` nor `dvh` knows of it. Nothing here resizes the pty.

import { useEffect } from "react";

/** Keep `--kb-term-vvh` on the panel's root equal to the room there is above the keyboard. */
export function useVisualHeight(root: HTMLElement | null): void {
  useEffect(() => {
    const vv = typeof window === "undefined" ? undefined : window.visualViewport;
    if (!vv || !root) return;
    const sync = (): void => {
      // Less what the sheet draws above the root (its handle): the dock's last row then ends at the keyboard.
      root.style.setProperty("--kb-term-vvh", `${Math.round(vv.height) - root.offsetTop}px`);
    };
    sync();
    vv.addEventListener("resize", sync);
    vv.addEventListener("scroll", sync);
    return () => {
      vv.removeEventListener("resize", sync);
      vv.removeEventListener("scroll", sync);
      root.style.removeProperty("--kb-term-vvh");
    };
  }, [root]);
}
