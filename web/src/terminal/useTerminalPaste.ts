// FUTERMPASTE / ATTACH - files pasted into, dropped on or chosen for the desktop panel. All of them go through
// `attach/attach.ts`: uploaded, then written on the prompt, never Enter.
//
// The paste listener is on the panel's host in the capture phase (the xterm textarea is its descendant, so the host
// sees the event first). It takes a paste that carries files, and one that carries nothing a terminal could take;
// every text paste, xterm's bracketed paste and Ctrl+Shift+V stay untouched. A drop is taken anywhere on the panel
// (`attach/useFileDrop.ts`). Nothing here touches the grid, and leaving the panel stops no upload.

import type { QueryClient } from "@tanstack/react-query";
import { useCallback, useEffect, useRef } from "react";
import { toast } from "../lib/toast";
import { attachFiles, namePasted, writtenSentence } from "./attach/attach";
import { useFileDrop } from "./attach/useFileDrop";
import { pastedAnyFiles, pastesNothing } from "./upload";

/** A picture pasted as plain text (Ctrl+Shift+V), or an empty clipboard. */
export const NOTHING_TO_PASTE = "Nothing to paste as text. For a picture press Ctrl+V.";

export interface TerminalPasteOptions {
  /** The panel host element ref: pastes are heard here. */
  hostRef: { current: HTMLElement | null };
  /** The whole panel: a file dropped anywhere on it is taken. */
  dropEl: HTMLElement | null;
  termId: string;
  harness: string;
  viewer: string | null;
  qc?: QueryClient;
  /** Listen only while a desktop terminal is mounted on the host. */
  active: boolean;
  /** The in-panel status line. */
  say: (message: string) => void;
  /** Give the terminal the keyboard. */
  focus: () => void;
}

export interface TerminalPaste {
  /** Files are dragged over the panel. */
  over: boolean;
  /** Take the keyboard, upload these files and write them on the prompt. */
  attach: (files: File[]) => void;
}

export function useTerminalPaste(opts: TerminalPasteOptions): TerminalPaste {
  const ref = useRef(opts);
  ref.current = opts;
  const { active, hostRef, termId, dropEl } = opts;

  const shown = useRef(true);
  useEffect(() => {
    shown.current = true;
    return () => {
      shown.current = false;
    };
  }, []);

  const run = useCallback(
    (files: File[]): void => {
      const { harness, viewer, qc } = ref.current;
      void attachFiles(termId, files, { harness, viewer, qc }).then(({ written }) => {
        if (written.length === 0) return;
        const said = writtenSentence(harness, written);
        // The panel may have been left, or show another terminal, while the files went up.
        if (shown.current && ref.current.termId === termId) ref.current.say(said);
        else toast.ok(said);
      });
    },
    [termId],
  );
  const attach = useCallback(
    (files: File[]): void => {
      // Now, not when the upload ends: the operator goes on typing meanwhile.
      ref.current.focus();
      run(files);
    },
    [run],
  );

  useEffect(() => {
    const host = hostRef.current;
    if (!active || !host) return;
    const onPaste = (e: Event): void => {
      const dt = (e as ClipboardEvent).clipboardData;
      const files = pastedAnyFiles(dt);
      const nothing = files.length === 0 && pastesNothing(dt);
      if (files.length === 0 && !nothing) return;
      e.preventDefault();
      e.stopPropagation();
      if (nothing) ref.current.say(NOTHING_TO_PASTE);
      else run(namePasted(files));
    };
    host.addEventListener("paste", onPaste, true);
    return () => host.removeEventListener("paste", onPaste, true);
  }, [active, hostRef, run]);

  const over = useFileDrop(dropEl, active, attach);
  return { over, attach };
}
