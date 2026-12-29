// "From 23:00 to 07:00": two times of day in steps of a quarter of an hour, in minutes after midnight. For the quiet
// hours and for the hours of the ideas in line; the daemon checks both the same (terminal/hours.rs).

import type { ReactElement } from "react";
import { DAY_MINUTES, STEP_MINUTES, clock } from "./quietHours";

const TIMES = Array.from({ length: DAY_MINUTES / STEP_MINUTES }, (_, i) => i * STEP_MINUTES);

function Time(props: {
  label: string;
  testid: string;
  className?: string;
  value: number;
  /** The other end: the two may not be the same. */
  not: number;
  disabled?: boolean;
  onChange: (minutes: number) => void;
}): ReactElement {
  const { label, testid, className, value, not, disabled, onChange } = props;
  return (
    <label>
      {label}{" "}
      <select className={className} data-testid={testid} value={value} disabled={disabled} onChange={(e) => onChange(Number(e.target.value))}>
        {TIMES.filter((t) => t !== not).map((t) => (
          <option key={t} value={t}>
            {clock(t)}
          </option>
        ))}
      </select>
    </label>
  );
}

export function HourRange(props: {
  from: number;
  to: number;
  /** The two selects are `<testid>-from` and `<testid>-to`. */
  testid: string;
  className?: string;
  disabled?: boolean;
  onChange: (change: { from: number } | { to: number }) => void;
}): ReactElement {
  const { from, to, testid, className, disabled, onChange } = props;
  const both = { className, disabled };
  return (
    <>
      <Time {...both} label="From" testid={`${testid}-from`} value={from} not={to} onChange={(minutes) => onChange({ from: minutes })} />{" "}
      <Time {...both} label="to" testid={`${testid}-to`} value={to} not={from} onChange={(minutes) => onChange({ to: minutes })} />
    </>
  );
}
