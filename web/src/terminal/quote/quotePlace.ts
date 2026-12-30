// QUOTE - where a quote of terminal `termId` goes: the parts of the page that know it say so while they are there.
// The newest answer to each question counts. In memory only.

/** The message field that stands for the prompt. */
export interface QuoteField {
  /** Take the keyboard and add `text` behind what is written: on a line of its own, or `inline` (no line break). */
  quote(text: string, inline: boolean): void;
}

export interface QuotePlace {
  /** The open message field, or null: the quote goes on the program's own prompt. */
  field: () => QuoteField | null;
  /** The person's text stands on the cursor's row, before the cursor. */
  rowHasText: () => boolean;
  /** A character stands right before the cursor. */
  touches: () => boolean;
  /** The program asked for bracketed paste; null when it is not known. */
  brackets: () => boolean | null;
  viewer: () => string | null;
  /** Give the keyboard to where the prompt is typed. */
  focus: () => void;
  /** This was written on the prompt. */
  wrote: (text: string) => void;
}

const places = new Map<string, Array<Partial<QuotePlace>>>();

/** Say a part of it. Returns what ends that. */
export function tellQuotePlace(termId: string, part: Partial<QuotePlace>): () => void {
  places.set(termId, [part, ...(places.get(termId) ?? [])]);
  return () => {
    const rest = (places.get(termId) ?? []).filter((p) => p !== part);
    if (rest.length === 0) places.delete(termId);
    else places.set(termId, rest);
  };
}

export function quotePlace<K extends keyof QuotePlace>(termId: string, key: K): QuotePlace[K] | undefined {
  for (const p of places.get(termId) ?? []) {
    const v = p[key];
    if (v !== undefined) return v as QuotePlace[K];
  }
  return undefined;
}
