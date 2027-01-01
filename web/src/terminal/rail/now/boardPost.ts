// NOW2 — what the questions and the notes of the Now tab share: how a post of theirs is written, why it was not taken,
// in the reader's words, and when the list may take in what is new.

import { useEffect, useState, type RefObject } from "react";
import { SPA_PROV, type SlateWriteResult } from "../../../hooks/useSlates";
import type { SlatePostBody } from "../../../api/slateTypes";
import { boardError } from "../../../lib/boardWords";

/** A post of the operator on this page. */
export const hisPost = (post: Omit<SlatePostBody, "prov">): SlatePostBody => ({ ...post, prov: SPA_PROV });

const WHY: Readonly<Record<string, string>> = {
  "slate-rate": "Too many posts in one minute. Try again in a moment.",
  "slate-closed": "The board is closed.",
  "line-too-long": "Too long: 200 characters at most.",
  "too-many-open-warns": "There is no room for another note. Remove one first.",
};

/** Said where he pressed; what he wrote stays. */
export function whyNot(r: Extract<SlateWriteResult, { ok: false }>): string {
  if (r.code !== null && Object.hasOwn(WHY, r.code)) return WHY[r.code];
  return r.why === "" ? "kb did not answer. Try again." : boardError(r.why);
}

const isField = (el: EventTarget | null): boolean => el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement;

/**
 * Whether he is at work in the tab `inside` is in: `writing` while a field there has the focus, `pressing` while a
 * button is held. What is new on the board waits for that, so nothing moves under his hand.
 */
export function useAtWork(inside: RefObject<HTMLElement | null>): { writing: boolean; pressing: boolean } {
  const [writing, setWriting] = useState(false);
  const [pressing, setPressing] = useState(false);
  useEffect(() => {
    const tab = inside.current?.closest<HTMLElement>('[data-testid="now-rail"]') ?? inside.current;
    if (tab === null) return;
    const look = (): void => setWriting(tab.contains(document.activeElement) && isField(document.activeElement));
    const down = (): void => setPressing(true);
    // After the click that the release makes.
    let timer = 0;
    const up = (): void => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setPressing(false), 0);
    };
    // The focus is nowhere for a moment between two fields.
    const out = (): void => void window.setTimeout(look, 0);
    look();
    tab.addEventListener("focusin", look);
    tab.addEventListener("focusout", out);
    tab.addEventListener("pointerdown", down);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
    return () => {
      window.clearTimeout(timer);
      tab.removeEventListener("focusin", look);
      tab.removeEventListener("focusout", out);
      tab.removeEventListener("pointerdown", down);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
    };
  }, [inside]);
  return { writing, pressing };
}
