// The reader's text size: whole px between two limits. No stored size means the terminal's own size.

export const READER_FONT_MIN = 10;
export const READER_FONT_MAX = 28;
/** Counted from only while neither a stored size nor the terminal's is known. */
const READER_FONT_FALLBACK = 14;

export interface ReaderFont {
  /** What the text is drawn at; null = nothing known, the stylesheet's own size stands. */
  px: number | null;
  /** The whole number the readout shows and a step starts from. */
  shown: number;
  /** Follows the terminal (no stored size). */
  auto: boolean;
  canSmaller: boolean;
  canLarger: boolean;
}

export function readerFont(stored: number | null, termPx: number | null): ReaderFont {
  const shown = stored ?? (termPx === null ? READER_FONT_FALLBACK : Math.round(termPx));
  return {
    px: stored ?? termPx,
    shown,
    auto: stored === null,
    canSmaller: shown > READER_FONT_MIN,
    canLarger: shown < READER_FONT_MAX,
  };
}

/** The size one step away, inside the limits. */
export function stepReaderFont(shown: number, dir: 1 | -1): number {
  return Math.min(READER_FONT_MAX, Math.max(READER_FONT_MIN, shown + dir));
}
