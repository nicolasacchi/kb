// The switch "Next time, reopen by itself": in the foot of the box and in Settings. It is off until he turns it on,
// and it is of the machine, not of this browser: the daemon keeps it.

import { useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { setReopenAlone } from "./restartApi";
import { keepNewer, RESTART_KEY, useRestart } from "./useRestart";
import "./restart.css";

/** Nothing while it is not read, or when this daemon has no such switch. */
export function AloneSwitch(): ReactElement | null {
  const qc = useQueryClient();
  const said = useRestart({ always: true });
  const [wish, setWish] = useState<boolean | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  if (!said) return null;
  const change = async (on: boolean): Promise<void> => {
    setWish(on);
    setFailure(null);
    try {
      await qc.cancelQueries({ queryKey: RESTART_KEY, exact: true });
      keepNewer(qc, await setReopenAlone(on));
    } catch (e) {
      setFailure(`This was not saved: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setWish(null);
    }
  };
  return (
    <>
      <label className="kb-alone">
        <input
          type="checkbox"
          data-testid="restart-alone"
          checked={wish ?? said.auto}
          onChange={(e) => {
            if (wish === null) void change(e.target.checked);
          }}
        />
        <span>Next time, reopen by itself</span>
      </label>
      <p className="muted">
        It begins when you look at a page of kb, never when the machine starts. Go on stays your press. An agent with its own schedule goes on
        with it.
      </p>
      {failure === null ? null : (
        <p role="alert" className="kb-rbox__failure">
          {failure}
        </p>
      )}
    </>
  );
}

/** The same switch in Settings. */
export function AloneSetting(): ReactElement | null {
  // The heading goes with it: an older daemon has neither.
  const said = useRestart({ always: true });
  return said ? (
    <section aria-label="After a restart of the machine" data-testid="settings-restart">
      <h3 className="settings__h3">After a restart of the machine</h3>
      <AloneSwitch />
    </section>
  ) : null;
}
