// PHIN3 - the `?direct=1|0` seed, applied at app boot.
//
// The pref store (`phoneDirectPref.ts`) reads `?direct=` the first time something
// asks for the pref, which is when a phone terminal or the Settings page mounts.
// On a session page that is several interactions after load, and the router may
// have rewritten the query by then, so the seed would be lost. This module has no
// imports and runs once from `main.tsx`: it writes the choice to storage and drops
// the param, so every later read sees the stored value.

/** localStorage key: "0" = direct typing off, absent = on. */
export const PHONE_DIRECT_KEY = "kb.term.phoneDirect";

/** Apply `?direct=1|0` from the current URL to storage, then strip it. Never throws. */
export function seedPhoneDirectFromUrl(): void {
  try {
    const url = new URL(window.location.href);
    const q = url.searchParams.get("direct");
    if (q === null) return;
    try {
      if (q === "0") window.localStorage.setItem(PHONE_DIRECT_KEY, "0");
      else if (q === "1") window.localStorage.removeItem(PHONE_DIRECT_KEY);
    } catch {
      // storage refused: the pref store still honours the param if it is the first reader
      return;
    }
    url.searchParams.delete("direct");
    window.history.replaceState(window.history.state, "", `${url.pathname}${url.search}${url.hash}`);
  } catch {
    // no URL or history API: nothing to seed
  }
}
