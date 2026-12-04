// PHINPREF - Settings > Terminal: the browser-local terminal preferences.
// The direct-typing switch writes the same pref the dock's in-terminal switch does (a live store,
// no reload); the notifications toggle is mounted as-is (it owns its own behaviour).

import type { ReactElement } from "react";
import NotifyToggle from "../notify/NotifyToggle";
import { PALETTE_CHORDS, isPaletteChord, paletteChordLabel, usePaletteChordPref } from "../commands/palette/paletteChord";
import { usePhoneDirectPref } from "./phoneDirectPref";

export default function TerminalPrefsSection(): ReactElement {
  const [on, setOn] = usePhoneDirectPref();
  const [chord, setChord] = usePaletteChordPref();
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
      <p>
        <label>
          Command palette shortcut (this browser){" "}
          <select
            data-testid="settings-palette-chord"
            value={chord}
            onChange={(e) => {
              if (isPaletteChord(e.target.value)) setChord(e.target.value);
            }}
          >
            {PALETTE_CHORDS.map((c) => (
              <option key={c} value={c}>
                {paletteChordLabel(c)}
              </option>
            ))}
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-palette-chord-caption">
        The harness no longer receives Meta-&lt;key&gt; for the chosen shortcut; choose Off to keep every key for the
        pane. The phone opens the same list with the Cmds key.
      </p>
      <NotifyToggle />
    </section>
  );
}
