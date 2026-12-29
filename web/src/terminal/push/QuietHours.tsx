// Settings > Terminal: the hours in which no device is told anything. They are the operator's and the same for every
// device; only "This device always rings" is of the device it is ticked on.

import type { ReactElement } from "react";
import type { TermPushQuiet } from "../../api/generated/TermPushQuiet";
import type { TermPushQuietWrite } from "../../api/generated/TermPushQuietWrite";
import { HourRange } from "./HourRange";
import { putQuiet } from "./pushApi";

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
            <HourRange testid="settings-quiet" from={quiet.from} to={quiet.to} disabled={busy} onChange={put} />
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
