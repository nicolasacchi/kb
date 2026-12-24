/**
 * Phone history cap. A phone also asks for this many lines when it connects, but an older daemon or
 * runner still sends the long history: the cap makes both the same terminal.
 */
export const PHONE_SCROLLBACK_CAP = 20_000;

/** The scrollback a terminal created for this form factor carries. */
export function scrollbackFor(profile: { scrollback: number }, phone: boolean): number {
  return phone ? Math.min(profile.scrollback, PHONE_SCROLLBACK_CAP) : profile.scrollback;
}
