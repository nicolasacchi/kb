// FUTERMFIT / BFONT — the terminal font stack and the webfont gate.
//
// The first `new Terminal` must not measure a fallback face: the panel waits
// for the webfonts (bounded) before it opens the stream. A face that arrives
// after the bound is reported through `done`, so the panel can re-measure and
// refit. The stack names the app's own JetBrains Mono (400, 700, italic and
// bold italic ship as real faces), then the self-hosted "KB Terminal Symbols"
// (box drawing and block elements from JetBrains Mono; powerline), then system symbol
// faces before the generic family. Every face has the same 0.6 em advance
// (`terminal-metrics.json`, pinned by fonts.assets.test.ts), so no face
// changes the cell size. Ligatures stay off.

export const TERM_FONT_FAMILY =
  '"JetBrains Mono", "KB Terminal Symbols", ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", ' +
  '"Noto Sans Symbols 2", "Noto Sans Symbols", "Apple Symbols", "Segoe UI Symbol", monospace';

/**
 * What the gate loads. `fonts.load(font, text)` only fetches faces whose
 * `unicode-range` covers `text` (default " "), so the symbol face needs sample
 * text inside its ranges (a box-drawing code point) or it would
 * never be requested ahead of the first paint. Size is irrelevant to which
 * file loads.
 */
export const TERM_FONT_LOADS: readonly { font: string; text?: string }[] = [
  { font: '14px "JetBrains Mono"' },
  { font: 'bold 14px "JetBrains Mono"' },
  { font: 'italic 14px "JetBrains Mono"' },
  { font: 'italic bold 14px "JetBrains Mono"' },
  { font: '14px "KB Terminal Symbols"', text: "\u2500" },
];

export const FONT_WAIT_MS = 1500;

export interface FontGate {
  /** Resolves `true` when every face loaded (or failed) within the bound, `false` when the bound won. */
  ready: Promise<boolean>;
  /** Resolves when every face has settled, whenever that is (immediately when there is no FontFaceSet). */
  done: Promise<void>;
}

type FontsLike = { load(font: string, text?: string): Promise<unknown> } | undefined | null;

export function fontGate(
  fonts: FontsLike,
  timeoutMs: number = FONT_WAIT_MS,
  setTimer: (fn: () => void, ms: number) => unknown = (fn, ms) => setTimeout(fn, ms),
  clearTimer: (h: unknown) => void = (h) => clearTimeout(h as number),
): FontGate {
  if (!fonts) return { ready: Promise.resolve(true), done: Promise.resolve() };
  // A rejected load (an unreadable face) is "settled": the fallback face is what there is.
  // All loads start together; `done` settles when every one has.
  const settle = (font: string, text?: string) =>
    Promise.resolve()
      .then(() => (text === undefined ? fonts.load(font) : fonts.load(font, text)))
      .then(
        () => undefined,
        () => undefined,
      );
  const done = Promise.all(TERM_FONT_LOADS.map((l) => settle(l.font, l.text))).then(() => undefined);
  const ready = new Promise<boolean>((resolve) => {
    const timer = setTimer(() => resolve(false), timeoutMs);
    void done.then(() => {
      clearTimer(timer);
      resolve(true);
    });
  });
  return { ready, done };
}
