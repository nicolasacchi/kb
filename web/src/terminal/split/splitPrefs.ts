// How wide the left of two terminals is, as this browser remembers it: one number for every pair.

import { EQUAL_SHARE } from "./splitModel";

export const SPLIT_SHARE_KEY = "kb-term-split";

export function readShare(): number {
  try {
    const n = Number(window.localStorage.getItem(SPLIT_SHARE_KEY) ?? EQUAL_SHARE);
    return n > 0 && n < 100 ? n : EQUAL_SHARE;
  } catch {
    return EQUAL_SHARE;
  }
}

export function writeShare(share: number): void {
  try {
    if (share === EQUAL_SHARE) window.localStorage.removeItem(SPLIT_SHARE_KEY);
    else window.localStorage.setItem(SPLIT_SHARE_KEY, String(share));
  } catch {
    // storage unavailable: the width just does not persist
  }
}
