// Settings > Terminal: the hours in which no device is told anything. They are the operator's and the same for every
// device; only "This device always rings" is of the device it is ticked on.

import type { ReactElement } from "react";
import type { TermPushQuiet } from "../../api/generated/TermPushQuiet";
import type { TermPushQuietWrite } from "../../api/generated/TermPushQuietWrite";
import { putQuiet } from "./pushApi";
import { DAY_MINUTES, STEP_MINUTES, clock } from "./quietHours";

const TIMES = Array.from({ length: DAY_MINUTES / STEP_MINUTES }, (_, i) => i * STEP_MINUTES);

function Time(props: {
  label: string;
  testid: string;
  value: number;
  /** The other end: the two may not be the same. */
  not: number;
  disabled: boolean;
  onChange: (minutes: number) => void;
}): ReactElement {
  const { label, testid, value, not, disabled, onChange } = props;
  return (
    <label>
      {label}{" "}
      <select data-testid={testid} value={value} disabled={disabled} onChange={(e) => onChange(Number(e.target.value))}>
        {TIMES.filter((t) => t !== not).map((t) => (
          <option key={t} value={t}>
            {clock(t)}
          </option>
        ))}
      </select>
    </label>
  );
}

export default function QuietHours(props: {
  quiet: TermPushQuiet;
  always: boolean;
  busy: boolean;
  run: (what: () => Promise<string | void>) => void;
  onAlways: (on: boolean) => void;
}): ReactElement {
  const { quiet, always, busy, run, onAlways } = props;
  const put = (change: Partial<TermPushQuietWrite>): void =>
    run(async () => {
      const { rev, ...now } = quiet;
      await putQuiet({ ...now, ...change }, rev);
    });
  return (
    <div data-testid="settings-quiet">
      <label>
        <input
          type="checkbox"
          data-testid="settings-quiet-on"
          checked={quiet.on}
          disabled={busy}
          onChange={(e) => put({ on: e.target.checked })}
        />{" "}
        Quiet hours
      </label>
      {quiet.on ? (
        <>
          <p>
            <Time
              label="From"
              testid="settings-quiet-from"
              value={quiet.from}
              not={quiet.to}
              disabled={busy}
              onChange={(from) => put({ from })}
            />{" "}
            <Time
              label="to"
              testid="settings-quiet-to"
              value={quiet.to}
              not={quiet.from}
              disabled={busy}
              onChange={(to) => put({ to })}
            />
          </p>
          <p>
            <label>
              <input
                type="checkbox"
                data-testid="settings-quiet-questions"
                checked={quiet.questions}
                disabled={busy}
                onChange={(e) => put({ questions: e.target.checked })}
              />{" "}
              Questions ring also at night
            </label>
          </p>
          <p>
            <label>
              <input
                type="checkbox"
                data-testid="settings-quiet-always"
                checked={always}
                disabled={busy}
                onChange={(e) => onAlways(e.target.checked)}
              />{" "}
              This device always rings
            </label>
          </p>
        </>
      ) : null}
      <p className="muted" data-testid="settings-quiet-caption">
        For all your devices, every day, each by its own clock. In these hours no message and no browser notification
        comes. When they end, one message says what came in and still waits for you.
      </p>
    </div>
  );
}
