// QUOTE - Alt+Q, on a computer: quote what is selected. The key is taken only while there is something to quote;
// else it goes to the program (zsh has a use for it). By its place on the keyboard, as the other Alt chords.

import { useEffect, useRef } from "react";

export const QUOTE_KEYS = "Alt+Q";
const PANE = '[data-testid="kb-terminal"]';

export function isQuoteChord(e: Pick<KeyboardEvent, "code" | "altKey" | "ctrlKey" | "metaKey" | "shiftKey"> & { isComposing?: boolean }): boolean {
  return e.code === "KeyQ" && e.altKey && !e.ctrlKey && !e.metaKey && !e.shiftKey && e.isComposing !== true;
}

interface Holder {
  run(): void;
  /** Something in the panel it belongs to. */
  root(): Element | null;
}

/** The newest last. */
const holders: Holder[] = [];

function onKey(e: KeyboardEvent): void {
  if (!isQuoteChord(e)) return;
  // With two terminals on the page the one that has the keyboard is meant.
  const here = document.activeElement?.closest(PANE) ?? null;
  const holder = [...holders].reverse().find((h) => here === null || h.root()?.closest(PANE) === here);
  if (!holder) return;
  // On window in the capture phase: a focused terminal never sees it.
  e.preventDefault();
  e.stopPropagation();
  if (!e.repeat) holder.run();
}

function hold(h: Holder): () => void {
  if (holders.length === 0) window.addEventListener("keydown", onKey, true);
  holders.push(h);
  return () => {
    holders.splice(holders.indexOf(h), 1);
    if (holders.length === 0) window.removeEventListener("keydown", onKey, true);
  };
}

/** Alt+Q runs `run` while it is not null. */
export function useQuoteKey(run: (() => void) | null, root: () => Element | null): void {
  const now = useRef({ run, root });
  now.current = { run, root };
  const on = run !== null;
  useEffect(() => (on ? hold({ run: () => now.current.run?.(), root: () => now.current.root() }) : undefined), [on]);
}
