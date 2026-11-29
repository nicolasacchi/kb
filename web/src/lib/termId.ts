// The terminal id grammar of every `/terminals/:id` and legacy `?term=` entry
// point: one home, no component import.

/**
 * A terminal id from a URL value: a plain lowercase token (letters, digits,
 * dash; the server validates the exact grammar and answers an unknown id with
 * a mapped 4xx), else none. Never a path, never a space.
 */
export function openTermParam(v: string | null): string | null {
  return v !== null && /^[a-z0-9][a-z0-9-]{0,31}$/.test(v) ? v : null;
}
