// ATTACH - a file dragged over one element and dropped on it. Heard in the bubble phase, so a target inside that
// took the drop keeps it.

import { useEffect, useRef, useState } from "react";
import { toast } from "../../lib/toast";
import { displayName } from "../files/displayName";
import { dragHasFiles, droppedParts } from "../upload";

/** The files of a drop; a folder in it is named and left out. Call it in the drop event itself. */
export function takeDropped(dt: DataTransfer | null): File[] {
  const { files, folders } = droppedParts(dt);
  for (const name of folders) toast.err(`${displayName(name)} is a folder. Choose its files, or send a zip.`);
  return files;
}

/** A drag that is over an element says so several times a second, also when the pointer rests. */
export const DRAG_GONE_MS = 1000;

/**
 * While `active`, files dropped on `el` go to `onFiles` (never with an empty list). True while files are dragged
 * over it.
 */
export function useFileDrop(el: HTMLElement | null, active: boolean, onFiles: (files: File[]) => void): boolean {
  const [over, setOver] = useState(false);
  const latest = useRef(onFiles);
  latest.current = onFiles;

  useEffect(() => {
    if (!el || !active) return;
    // The browser reports every element on the way: enter and leave are counted, not believed.
    let inside = 0;
    // An element that is taken off the page under the pointer (a program's output, a turn that grows) never reports
    // its leave, and a drag from outside the browser has no `dragend`: silence ends it as well.
    let quiet: number | undefined;
    const clear = (): void => {
      window.clearTimeout(quiet);
      inside = 0;
      setOver(false);
    };
    const enter = (e: DragEvent): void => {
      if (dragHasFiles(e.dataTransfer)) inside += 1;
    };
    const leave = (e: DragEvent): void => {
      if (!dragHasFiles(e.dataTransfer)) return;
      inside -= 1;
      if (inside <= 0) clear();
    };
    const dragOver = (e: DragEvent): void => {
      if (!dragHasFiles(e.dataTransfer)) return;
      window.clearTimeout(quiet);
      if (e.defaultPrevented) return setOver(false);
      e.preventDefault();
      if (e.dataTransfer) e.dataTransfer.dropEffect = "copy";
      setOver(true);
      quiet = window.setTimeout(clear, DRAG_GONE_MS);
    };
    const drop = (e: DragEvent): void => {
      const mine = !e.defaultPrevented && dragHasFiles(e.dataTransfer);
      clear();
      if (!mine) return;
      e.preventDefault();
      e.stopPropagation();
      const files = takeDropped(e.dataTransfer);
      if (files.length > 0) latest.current(files);
    };
    el.addEventListener("dragenter", enter);
    el.addEventListener("dragleave", leave);
    el.addEventListener("dragover", dragOver);
    el.addEventListener("drop", drop);
    window.addEventListener("dragend", clear);
    return () => {
      el.removeEventListener("dragenter", enter);
      el.removeEventListener("dragleave", leave);
      el.removeEventListener("dragover", dragOver);
      el.removeEventListener("drop", drop);
      window.removeEventListener("dragend", clear);
      clear();
    };
  }, [el, active]);

  return over;
}
