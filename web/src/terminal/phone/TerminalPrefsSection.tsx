// PHINPREF - Settings > Terminal: the browser-local terminal preferences.
// The direct-typing switch writes the same pref the dock's in-terminal switch does (a live store,
// no reload); the notifications toggle is mounted as-is (it owns its own behaviour).

import { useState, type ReactElement } from "react";
import NotifyToggle from "../notify/NotifyToggle";
import { NOTIFY_SAYS, getNotifySays, setNotifySays, type NotifySays } from "../notify/notifyPref";
import { CONTEXT_LIMITS, getContextLimit, setContextLimit, type ContextLimit } from "../notify/contextFull";
import { PALETTE_CHORDS, isPaletteChord, paletteChordLabel, usePaletteChordPref } from "../commands/palette/paletteChord";
import { paletteMayTake, useJumpChordPref } from "../switcher/jumpChord";
import { useSideArrowsPref } from "../switcher/sideArrows";
import { isOpenAs, setOpenAs, useOpenAs } from "../openAs";
import { usePhoneDirectPref, usePhoneSuggestOff } from "./phoneDirectPref";
import { kbdPlatform } from "./inputProxy";
import LinksOutSetting from "./LinksOutSetting";

const SAYS: Record<NotifySays, string> = {
  someone: "Only that a terminal needs me",
  project: "Also the project",
  name: "Also the project and the terminal's name",
};

export default function TerminalPrefsSection(): ReactElement {
  const [on, setOn] = usePhoneDirectPref();
  const [chord, setChord] = usePaletteChordPref();
  const jump = useJumpChordPref();
  const [sideArrows, setSideArrows] = useSideArrowsPref();
  const [suggestOff, setSuggestOff] = usePhoneSuggestOff();
  const [limit, setLimit] = useState<ContextLimit>(() => getContextLimit());
  const [says, setSays] = useState<NotifySays>(() => getNotifySays());
  const openAs = useOpenAs();
  const platform = kbdPlatform(typeof navigator === "undefined" ? {} : navigator);
  const ios = platform === "ios";
  return (
    <section aria-label="Terminal preferences" data-testid="settings-terminal-prefs">
      <p>
        <label>
          Open agents as{" "}
          <select
            data-testid="settings-open-as"
            value={openAs}
            onChange={(e) => {
              if (isOpenAs(e.target.value)) setOpenAs(e.target.value);
            }}
          >
            <option value="terminal">Terminal</option>
            <option value="conversation">Conversation</option>
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-open-as-caption">
        For this browser. Conversation opens Claude and omp as text you can read and answer, which is faster. The terminal connects when you press Show terminal. A shell always opens as a terminal.
      </p>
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
          Keyboard suggestions{" "}
          <select
            data-testid="settings-phone-suggest"
            value={ios || !suggestOff ? "on" : "off"}
            disabled={ios}
            onChange={(e) => setSuggestOff(e.target.value === "off")}
          >
            <option value="on">On</option>
            <option value="off">Off</option>
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-phone-suggest-caption">
        {ios
          ? "Not available on iPhone: it would show the password AutoFill bar. The keyboard hints already sent are used."
          : "Off hides the suggestion bar and stops autocorrect in the terminal, but you lose swipe typing and voice typing there. The message composer keeps both."}
        {!ios && platform === "other" ? " Android only." : ""}
      </p>
      <LinksOutSetting />
      <p>
        <label>
          Command palette shortcut (this browser){" "}
          <select
            data-testid="settings-palette-chord"
            value={chord}
            onChange={(e) => {
              const c = e.target.value;
              if (isPaletteChord(c) && paletteMayTake(c, chord, jump.wish)) setChord(c);
            }}
          >
            {PALETTE_CHORDS.map((c) => {
              const free = paletteMayTake(c, chord, jump.wish);
              return (
                <option key={c} value={c} disabled={!free}>
                  {paletteChordLabel(c)}
                  {free ? "" : " (opens the list of terminals)"}
                </option>
              );
            })}
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-palette-chord-caption">
        The harness no longer receives Meta-&lt;key&gt; for the chosen shortcut; choose Off to keep every key for the
        pane. On a phone the same list is under More, Commands.
      </p>
      <p>
        <label>
          List of terminals shortcut (this browser){" "}
          <select
            data-testid="settings-jump-chord"
            value={jump.chord}
            onChange={(e) => {
              if (isPaletteChord(e.target.value)) jump.set(e.target.value);
            }}
          >
            {PALETTE_CHORDS.map((c) => {
              const taken = c !== "off" && c === chord;
              return (
                <option key={c} value={c} disabled={taken}>
                  {paletteChordLabel(c)}
                  {taken ? " (opens the commands)" : ""}
                </option>
              );
            })}
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-jump-chord-caption">
        Opens the list from the terminal, the conversation or the Terminals page. Enter there goes back to the last
        terminal.
        {jump.chord === jump.wish ? "" : ` ${paletteChordLabel(jump.wish)} opens the commands, so the list has ${paletteChordLabel(jump.chord)}.`}
      </p>
      <label>
        <input
          type="checkbox"
          data-testid="settings-side-arrows"
          checked={sideArrows}
          onChange={(e) => setSideArrows(e.target.checked)}
        />{" "}
        Alt+Left and Alt+Right change terminal
      </label>
      <p className="muted" data-testid="settings-side-arrows-caption">
        On by default, for this browser. Alt+Right goes to the next terminal that needs you, Alt+Left to the one you saw
        before. In a program, move one word with Alt+B and Alt+F instead; in some, Ctrl+Left and Ctrl+Right do it too.
        Untick this to give both keys back to the program. On a Mac, Option+B and Option+F write a character in a
        terminal of the browser: to move by words there, untick this.
      </p>
      <NotifyToggle />
      <p>
        <label>
          A notification says{" "}
          <select
            data-testid="settings-notify-says"
            value={says}
            onChange={(e) => {
              const next = NOTIFY_SAYS.find((s) => s === e.target.value) ?? "name";
              setNotifySays(next);
              setSays(next);
            }}
          >
            {NOTIFY_SAYS.map((s) => (
              <option key={s} value={s}>
                {SAYS[s]}
              </option>
            ))}
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-notify-says-caption">
        One comes when you are in no kb window of this browser. It never says what is asked.
      </p>
      <p>
        <label>
          Tell me when a session's context is almost full{" "}
          <select
            data-testid="settings-context-limit"
            value={String(limit)}
            onChange={(e) => {
              const next = CONTEXT_LIMITS.find((n) => String(n) === e.target.value) ?? "off";
              setContextLimit(next);
              setLimit(next);
            }}
          >
            {CONTEXT_LIMITS.map((n) => (
              <option key={n} value={String(n)}>
                {`From ${n}%`}
              </option>
            ))}
            <option value="off">Off</option>
          </select>
        </label>
      </p>
      <p className="muted" data-testid="settings-context-limit-caption">
        Once per session, on this browser; again after its context was compacted. Only for agents that report how full it is.
      </p>
    </section>
  );
}
