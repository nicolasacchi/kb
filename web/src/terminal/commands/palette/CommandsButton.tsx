// CMDPALETTE: the header Commands button, owner of the palette's open state
// and of the palette shortcut. Passed through TerminalPanel's `headerActions`.
// It is one icon of the title bar's toolbar (TERMUI): its name and icon are the
// Commands verb's (`moreVerbs.ts`), and the bar may fold it into the More menu,
// whose Commands row clicks this button. Folded, it stays mounted (hidden by
// the bar's CSS), so the shortcut and the palette keep working.
//
// The shortcut (CMDKEYS: a browser-local pref, Alt+K by default, see
// `paletteChord.ts`) is a window keydown listener in the CAPTURE phase,
// registered only while this button is mounted (the terminal page) and only
// while the pref is not `off`. It matches `event.code` with Alt alone, and
// stops the event so the pane never sees it. No bare key and no Ctrl chord is
// bound. The chord reaches a pty as ESC-<key> (Meta-<key>): the one accepted
// loss, named in the dialog footer and in Settings > Terminal. With two terminals
// on the page the chord is the active pane's.

import { useCallback, useEffect, useLayoutEffect, useRef, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { barTestId, barVerb } from "../../moreVerbs";
import { focusBack } from "../../barFocus";
import { typesInTerminal } from "../../focusIntent";
import { useIsActivePane } from "../../split/paneContext";
import { CommandPalette } from "./CommandPalette";
import { DEFAULT_PALETTE_CHORD, matchesChord, paletteChordLabel, usePaletteChord } from "./paletteChord";
import { focusTerminalPane } from "./sendEntry";

const VERB = barVerb("commands");
const Glyph = Icon[VERB.icon];

/** Whether `e` is the DEFAULT chord (Alt+K); the live chord is the pref. */
export function isPaletteChord(e: KeyboardEvent): boolean {
  return matchesChord(e, DEFAULT_PALETTE_CHORD);
}

export function CommandsButton({ termId, harness }: { termId: string; harness: string }): ReactElement {
  const [open, setOpen] = useState(false);
  const phone = usePhonePanel();
  const btn = useRef<HTMLButtonElement | null>(null);
  const restore = useRef<"button" | "pane" | null>(null);
  // Whether the palette was opened by its shortcut while the keyboard was in the terminal: a
  // dismissal then gives the keyboard back to the terminal, not to the button.
  const fromPane = useRef(false);
  const chord = usePaletteChord();
  const activePane = useIsActivePane();

  useEffect(() => {
    if (chord === "off" || !activePane) return;
    const onKey = (e: KeyboardEvent): void => {
      if (!matchesChord(e, chord)) return;
      e.preventDefault();
      e.stopPropagation();
      fromPane.current = typesInTerminal();
      setOpen(true);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [chord, activePane]);

  // Focus moves only AFTER the modal dialog is gone (a modal dialog makes the rest inert).
  // A layout effect: it runs in the same synchronous commit that removes the
  // dialog, so no frame (and no observer callback) ever sees focus on <body>.
  useLayoutEffect(() => {
    if (open || restore.current === null) return;
    const to = restore.current;
    restore.current = null;
    if (to === "pane") {
      focusTerminalPane();
      return;
    }
    btn.current?.focus();
    // A button the bar has folded away cannot take focus: More, where its row is, gets it; a bar
    // with no More hands it to the terminal instead of nothing.
    if (document.activeElement !== btn.current && !focusBack(btn.current?.closest(".kb-term__bar") ?? null, null)) focusTerminalPane();
  }, [open]);

  const dismiss = useCallback(() => {
    restore.current = fromPane.current ? "pane" : "button";
    setOpen(false);
  }, []);
  const sent = useCallback(() => {
    restore.current = phone ? "button" : "pane";
    setOpen(false);
  }, [phone]);

  // The phone header has no height to spare (the landscape dock keeps half the
  // sheet for the pane); the phone reaches the same list through the
  // More sheet's Commands row, so no header button there.
  if (phone) return <></>;

  return (
    <>
      <IconBtn
        ref={btn}
        label={VERB.label}
        // The glyph's own default is a 12 px keycap; in the toolbar it is as large as its neighbours.
        icon={<Glyph aria-hidden="true" width={14} height={14} />}
        testId={barTestId(VERB)}
        size="sm"
        className="kb-term__vbtn"
        attrs={{ "data-bar-verb": VERB.id }}
        aria-haspopup="dialog"
        aria-keyshortcuts={chord === "off" ? undefined : paletteChordLabel(chord)}
        {...(chord === "off" ? {} : { keys: paletteChordLabel(chord) })}
        onClick={() => {
          fromPane.current = false;
          setOpen(true);
        }}
      />
      {open && <CommandPalette termId={termId} harness={harness} onDismiss={dismiss} onSent={sent} />}
    </>
  );
}
