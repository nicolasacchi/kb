// SEARCH - a hit of the search over all terminals opens its terminal, whose Find starts with the
// text that was found. The text waits here for the panel that opens: in memory only, because it is a
// terminal's content (an address and a history entry are both written down). It is for one terminal,
// is taken once, and is forgotten when that terminal has not opened within a few seconds.

/** A terminal that opens later than this does not start its Find. */
export const FIND_OFFER_MS = 10_000;

let offer: { readonly id: string; readonly text: string; readonly timer: number } | null = null;

const forget = (): void => {
  if (offer !== null) window.clearTimeout(offer.timer);
  offer = null;
};

/** Terminal `id` is about to open: its Find starts with `text`. */
export function offerFind(id: string, text: string): void {
  forget();
  offer = { id, text, timer: window.setTimeout(forget, FIND_OFFER_MS) };
}

/** A text waits for the Find of terminal `id`. It is not taken. */
export function findOffered(id: string): boolean {
  return offer !== null && offer.id === id;
}

/** The text the Find of terminal `id` starts with, once; null when there is none. */
export function takeFind(id: string): string | null {
  if (offer === null || offer.id !== id) return null;
  const { text } = offer;
  forget();
  return text;
}
