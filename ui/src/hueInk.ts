// A tag or a session has a colour of its own, made for dots and stripes: as TEXT it is far too pale on a light
// ground. `hueInk` gives the same hue at a lightness that reads (4.5:1 on every surface and on a selected row, in
// every theme). The two bounds are theme tokens, so a theme switch needs no re-render.

/** `color: hueInk(tagColor(tag))`. `color` is any CSS colour; one that already reads is left as it is. */
export function hueInk(color: string): string {
  return `oklch(from ${color} clamp(var(--hue-ink-min), l, var(--hue-ink-max)) c h)`;
}
