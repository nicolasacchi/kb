// "Start by itself" in the save form: a time, the days, and whose clock that is.

import { useId, type ReactElement } from "react";
import { DAYS, DAY_NAMES, newTimer, withDay, type TermLaunchTimer } from "./timer";

export function TimerFields({
  timer,
  issue,
  onChange,
}: {
  timer: TermLaunchTimer | null;
  /** Why it cannot start by itself, or null. */
  issue: string | null;
  onChange: (timer: TermLaunchTimer | null) => void;
}): ReactElement {
  const noteId = useId();
  return (
    <div role="group" aria-label="Start at a set time" className="kb-saved__timer" data-testid="launch-timer">
      <label className="kb-launch__check">
        <input
          type="checkbox"
          data-testid="launch-timer-on"
          checked={timer !== null}
          // One that is on can be taken off, whatever the form says now.
          disabled={issue !== null && timer === null}
          aria-describedby={noteId}
          onChange={(e) => onChange(e.target.checked ? newTimer() : null)}
        />
        <span>Start by itself at a set time</span>
      </label>
      {timer !== null && (
        <div className="kb-saved__when">
          <input
            type="time"
            className="kb-saved__time"
            aria-label="Time"
            data-testid="launch-timer-at"
            required
            value={timer.at}
            onChange={(e) => onChange({ ...timer, at: e.target.value.slice(0, 5) })}
          />
          <div role="group" aria-label="Days" className="kb-saved__days">
            {DAYS.map((day, i) => {
              const on = timer.days.includes(i + 1);
              return (
                <button
                  key={day}
                  type="button"
                  className={`kb-saved__day${on ? " kb-saved__day--on" : ""}`}
                  aria-label={DAY_NAMES[i]}
                  aria-pressed={on}
                  data-testid={`launch-timer-day-${i + 1}`}
                  onClick={() => onChange({ ...timer, days: withDay(timer.days, i + 1, !on) })}
                >
                  {day}
                </button>
              );
            })}
          </div>
        </div>
      )}
      <small id={noteId} data-testid="launch-timer-note">
        {issue ??
          (timer === null
            ? "kb starts it and sends the first prompt, with every page closed."
            : `On the clock of ${timer.zone}. kb starts it and sends the first prompt, with every page closed. It is left out while the terminal of the time before still works.`)}
      </small>
    </div>
  );
}
