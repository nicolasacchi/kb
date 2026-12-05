// CMDPALETTE: the header Commands button, owner of the palette's open state
// and of the palette shortcut. Passed through TerminalPanel's `headerActions`.
//
// The shortcut (CMDKEYS: a browser-local pref, Alt+K by default, see
// `paletteChord.ts`) is a window keydown listener in the CAPTURE phase,
// registered only while this button is mounted (the terminal page) and only
// while the pref is not `off`. It matches `event.code` with Alt alone, and
// stops the event so the pane never sees it. No bare key and no Ctrl chord is
// bound. The chord reaches a pty as ESC-<key> (Meta-<key>): the one accepted
// loss, named in the dialog footer and in Settings > Terminal.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactElement } from "react";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { CommandPalette } from "./CommandPalette";
import { DEFAULT_PALETTE_CHORD, matchesChord, paletteChordLabel, usePaletteChord } from "./paletteChord";
import { focusTerminalPane } from "./sendEntry";

/** Whether `e` is the DEFAULT chord (Alt+K); the live chord is the pref. */
export function isPaletteChord(e: KeyboardEvent): boolean {
  return matchesChord(e, DEFAULT_PALETTE_CHORD);
}

export function CommandsButton({ termId, harness }: { termId: string; harness: string }): ReactElement {
  const [open, setOpen] = useState(false);
  const phone = usePhonePanel();
  const btn = useRef<HTMLButtonElement | null>(null);
  const restore = useRef<"button" | "pane" | null>(null);
  const chord = usePaletteChord();

  useEffect(() => {
    if (chord === "off") return;
    const onKey = (e: KeyboardEvent): void => {
      if (!matchesChord(e, chord)) return;
      e.preventDefault();
      e.stopPropagation();
      setOpen(true);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [chord]);

  // Focus moves only AFTER the modal dialog is gone (a modal dialog makes the rest inert).
  // A layout effect: it runs in the same synchronous commit that removes the
  // dialog, so no frame (and no observer callback) ever sees focus on <body>.
  useLayoutEffect(() => {
    if (open || restore.current === null) return;
    const to = restore.current;
    restore.current = null;
    if (to === "pane") focusTerminalPane();
    else btn.current?.focus();
  }, [open]);

  const dismiss = useCallback(() => {
    restore.current = "button";
    setOpen(false);
  }, []);
  const sent = useCallback(() => {
    restore.current = phone ? "button" : "pane";
    setOpen(false);
  }, [phone]);

  // The phone header has no height to spare (the landscape dock keeps half the
  // sheet for the pane); the phone reaches the same list through the rail's
  // Commands tab, so no header button there.
  if (phone) return <></>;

  return (
    <>
      <button
        ref={btn}
        type="button"
        className="kb-cmdp__open"
        data-testid="kb-term-commands-btn"
        aria-haspopup="dialog"
        aria-keyshortcuts={chord === "off" ? undefined : paletteChordLabel(chord)}
        title={chord === "off" ? "Commands" : `Commands (${paletteChordLabel(chord)})`}
        onClick={() => setOpen(true)}
      >
        Commands
      </button>
      {open && <CommandPalette termId={termId} harness={harness} onDismiss={dismiss} onSent={sent} />}
    </>
  );
}
