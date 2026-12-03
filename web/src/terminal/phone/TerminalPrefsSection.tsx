// PHINPREF - Settings > Terminal: the browser-local terminal preferences.
// The direct-typing switch writes the same pref the dock's in-terminal switch does (a live store,
// no reload); the notifications toggle is mounted as-is (it owns its own behaviour).

import type { ReactElement } from "react";
import NotifyToggle from "../notify/NotifyToggle";
import { usePhoneDirectPref } from "./phoneDirectPref";

export default function TerminalPrefsSection(): ReactElement {
  const [on, setOn] = usePhoneDirectPref();
  return (
    <section aria-label="Terminal preferences" data-testid="settings-terminal-prefs">
      <label>
        <input
          type="checkbox"
          data-testid="settings-phone-direct"
          checked={on}
          onChange={(e) => setOn(e.target.checked)}
        />{" "}
        Type directly in the terminal on this phone
      </label>
      <p className="muted" data-testid="settings-phone-direct-caption">
        On by default. Browser-local. If typing misbehaves on your keyboard, untick this to use the message composer instead.
      </p>
      <NotifyToggle />
    </section>
  );
}
