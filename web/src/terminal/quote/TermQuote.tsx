// QUOTE - over a terminal: Quote for what is selected in it, and for what its program has just copied by itself (both
// agents copy a selection made with the mouse when the button goes up). Nothing here touches a selection before the
// press, and nothing takes the keyboard.

import { useEffect, useRef, useState, type ReactElement, type RefObject } from "react";
import { cleanCopy } from "../copyText";
import { harnessCaps, programCopyBroken, programCopyMargin } from "../harnessCaps";
import { selectionCovered, type SelectionTerm } from "../input";
import { joinBroken } from "./joinLines";
import { placeQuote, QuoteButton, type Spot } from "./QuoteButton";
import { quoteOnPrompt } from "./quote";
import { isQuoteChord, useQuoteKey } from "./quoteKey";
import { tidyQuote } from "./quoteText";

/** A text the program put on the clipboard. A new object for each copy. */
export interface ProgramCopy {
  text: string;
}

/** What this reads of the Terminal. A fake in a test may have less. */
export interface QuoteTerm {
  readonly cols: number;
  readonly rows: number;
  readonly element?: HTMLElement | undefined;
  readonly buffer: { readonly active: { readonly viewportY: number } };
  hasSelection?(): boolean;
  getSelection?(): string;
  getSelectionPosition?(): { start: { x: number; y: number }; end: { x: number; y: number } } | undefined;
  clearSelection?(): void;
  onSelectionChange?(cb: () => void): { dispose(): void };
  onScroll?(cb: () => void): { dispose(): void };
}

export interface TermQuoteProps {
  term: QuoteTerm | null;
  termId: string;
  harness: string;
  copied: ProgramCopy | null;
  /** The box the button stands in. */
  pane?: RefObject<HTMLElement | null>;
  /** Find marks its hits with the terminal's own selection: nothing is offered then. */
  off?: boolean;
  /** Where what lies over the terminal's upper part ends (px of the window), or null. */
  coveredTo?: () => number | null;
  /** The Conversation view lies over the terminal. */
  reader?: boolean;
  phone?: boolean;
}

/** The copies that were offered: one is offered once, when it comes, and not again by a view that is mounted anew. */
const offered = new WeakSet<ProgramCopy>();

/** How long a program's copy is offered: its own selection may be gone, and nobody tells. */
export const COPY_OFFER_MS = 15_000;
/** The mouse button went up this shortly before the program copied: the text stands there. */
const RELEASE_MS = 2_000;

interface Offer {
  from: "screen" | "program";
  text: string;
  at: Spot | null;
}

/** The text of the terminal's selection, as it is quoted. */
export function screenText(raw: string, cols: number, startCol: number): string {
  const text = tidyQuote(joinBroken(raw, cleanCopy(raw, startCol), cols, startCol));
  // The dot Claude Code draws before an answer, whose further lines then stand under its first word.
  const lines = text.split("\n");
  if (!/^[●⏺] /.test(lines[0]) || !lines.slice(1).every((l) => l === "" || l.startsWith("  "))) return text;
  return lines.map((l) => l.slice(2)).join("\n");
}

function spotOf(term: QuoteTerm, pane: HTMLElement | null | undefined): Spot | null {
  const screen = term.element?.querySelector(".xterm-screen")?.getBoundingClientRect();
  const range = term.getSelectionPosition?.();
  if (!screen || !pane || !range || !(screen.height > 0) || !(term.rows > 0)) return null;
  const h = screen.height / term.rows;
  const top = screen.top + (range.end.y - term.buffer.active.viewportY) * h;
  const right = screen.left + (range.end.x * screen.width) / Math.max(1, term.cols);
  const box = pane.getBoundingClientRect();
  return placeQuote({ left: right, right, top, bottom: top + h }, box, box);
}

export function TermQuote(p: TermQuoteProps): ReactElement | null {
  const { term, termId, harness, copied, pane, off = false, reader = false, phone = false } = p;
  const [offer, setOffer] = useState<Offer | null>(null);
  const covered = useRef(p.coveredTo);
  covered.current = p.coveredTo;
  const released = useRef<{ x: number; y: number; t: number } | null>(null);

  const lookAgain = useRef<() => void>(() => undefined);
  // Only an agent breaks its lines itself: those of a shell's programs are what they printed.
  const agent = harnessCaps(harness).conversation;

  useEffect(() => {
    if (!term || off) {
      setOffer(null);
      return;
    }
    const look = (): void => {
      const raw = term.hasSelection?.() === true ? (term.getSelection?.() ?? "") : "";
      const hidden = raw !== "" && selectionCovered(term as unknown as SelectionTerm, covered.current?.() ?? null);
      const text = raw === "" || hidden ? "" : screenText(raw, agent ? term.cols : 0, term.getSelectionPosition?.()?.start.x ?? 0);
      if (text === "") setOffer((cur) => (cur?.from === "program" ? cur : null));
      else setOffer({ from: "screen", text, at: spotOf(term, pane?.current) });
    };
    lookAgain.current = look;
    const subs = [
      term.onSelectionChange?.(look),
      term.onScroll?.(() => {
        if (term.hasSelection?.() === true) look();
      }),
    ];
    return () => {
      for (const s of subs) s?.dispose();
      lookAgain.current = () => undefined;
    };
  }, [term, off, pane, agent]);

  // The Conversation view opened over the selection: the button would stand on the wrong text. It is back with the
  // selection when the view closes.
  const wasReader = useRef(reader);
  useEffect(() => {
    if (wasReader.current === reader) return;
    wasReader.current = reader;
    if (reader) setOffer(null);
    else lookAgain.current();
  }, [reader]);

  useEffect(() => {
    if (copied === null || offered.has(copied)) return;
    offered.add(copied);
    if (off) return;
    const text = screenText(copied.text, programCopyBroken(harness) ? (term?.cols ?? 0) : 0, programCopyMargin(harness));
    if (text === "") return;
    const up = released.current;
    const box = pane?.current?.getBoundingClientRect();
    const at = up !== null && box && Date.now() - up.t < RELEASE_MS ? placeQuote({ left: up.x, right: up.x, top: up.y, bottom: up.y }, box, box) : null;
    setOffer({ from: "program", text, at });
  }, [copied, off, harness, term, pane]);

  useEffect(() => {
    if (offer?.from !== "program") return;
    const timer = window.setTimeout(() => setOffer((cur) => (cur === offer ? null : cur)), COPY_OFFER_MS);
    return () => window.clearTimeout(timer);
  }, [offer]);

  // The program's selection is its own: a key, a press or a scroll there ends it, as far as anybody can tell.
  useEffect(() => {
    const el = pane?.current;
    if (!el) return;
    const end = (): void => setOffer((cur) => (cur?.from === "program" ? null : cur));
    const onKey = (e: KeyboardEvent): void => {
      if (!["Alt", "Control", "Shift", "Meta", "AltGraph"].includes(e.key) && !isQuoteChord(e)) end();
    };
    const onDown = (e: PointerEvent): void => {
      if (!(e.target instanceof Element && e.target.closest(".kb-quote"))) end();
    };
    const onUp = (e: PointerEvent): void => {
      released.current = { x: e.clientX, y: e.clientY, t: Date.now() };
    };
    el.addEventListener("keydown", onKey, true);
    el.addEventListener("pointerdown", onDown, true);
    el.addEventListener("wheel", end, { capture: true, passive: true });
    window.addEventListener("pointerup", onUp, true);
    return () => {
      el.removeEventListener("keydown", onKey, true);
      el.removeEventListener("pointerdown", onDown, true);
      el.removeEventListener("wheel", end, true);
      window.removeEventListener("pointerup", onUp, true);
    };
  }, [pane]);

  const press = (): void => {
    if (offer === null) return;
    quoteOnPrompt(termId, harness, offer.text, () => {
      if (offer.from === "screen") term?.clearSelection?.();
      setOffer(null);
    });
  };
  useQuoteKey(offer === null || phone ? null : press, () => pane?.current ?? null);
  return offer === null ? null : <QuoteButton at={phone ? null : offer.at} phone={phone} onQuote={press} />;
}
