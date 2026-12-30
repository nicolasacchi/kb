// ATTACH - a file dropped beside a terminal would open in place of the page, and every terminal with it. A file
// drag that nothing on the page took is refused: the pointer says so, and the drop does nothing.

import { useEffect } from "react";
import { dragHasFiles } from "../upload";

/** Used once, by the page that holds the terminals. In the bubble phase on the window, after every target. */
export function useDropGuard(): void {
  useEffect(() => {
    const refuse = (e: DragEvent): void => {
      if (e.defaultPrevented || !dragHasFiles(e.dataTransfer)) return;
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "none";
    };
    window.addEventListener("dragover", refuse);
    window.addEventListener("drop", refuse);
    return () => {
      window.removeEventListener("dragover", refuse);
      window.removeEventListener("drop", refuse);
    };
  }, []);
}
