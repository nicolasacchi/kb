// Settings > Terminal: messages to this device while no page of kb is open on it, and the other devices that get them.

import { useEffect, useId, useState, type ReactElement } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import type { TermPushTest } from "../../api/generated/TermPushTest";
import QuietHours from "./QuietHours";
import { PushDenied, forgotten, pushSupport, registered, turnOff, turnOn, type PushSupport } from "./device";
import { TERM_PUSH_KEY, fetchPush, removePush, testPush } from "./pushApi";
import { alwaysRings, clock, keepAlways } from "./quietHours";

export const CANNOT: Record<Exclude<PushSupport, "ok">, string> = {
  install: "On an iPhone or iPad, add kb to the Home Screen first and open it from there.",
  insecure: "This page is not opened over https, so the browser does not allow it.",
  none: "This browser cannot get push messages.",
};

export const TEST_SAID: Record<TermPushTest["outcome"], string> = {
  accepted: "Sent. It shows on this device in a moment; if not, look at the device's own notification settings.",
  gone: "The browser had dropped its subscription. Turn it on again.",
  refused: "The browser's push service refused the message",
  unreachable: "kb could not reach the browser's push service.",
};

/** Added when the test came in the quiet hours. */
export const quietNow = (to: number): string => ` It is quiet on this device now: other messages wait until ${clock(to)}.`;

export default function PushSection(): ReactElement {
  const support = pushSupport();
  const headingId = useId();
  const queryClient = useQueryClient();
  const query = useQuery({ queryKey: TERM_PUSH_KEY, queryFn: ({ signal }) => fetchPush(signal), retry: false });
  const [mine, setMine] = useState(registered);
  const [busy, setBusy] = useState(false);
  const [said, setSaid] = useState("");
  const devices = query.data?.devices;
  // Undefined also for a daemon that has none.
  const quiet = query.data?.quiet;
  const known = mine !== null && devices?.some((d) => d.id === mine.id) === true;

  useEffect(() => {
    if (devices === undefined || mine === null || known || busy) return;
    forgotten();
    setMine(null);
  }, [devices, mine, known, busy]);

  const run = (what: () => Promise<string | void>): void => {
    setBusy(true);
    setSaid("");
    void what()
      .catch((e: unknown) => {
        if (!(e instanceof PushDenied)) return `Failed: ${e instanceof Error ? e.message : String(e)}`;
        return "The browser blocks notifications from kb. Allow them in its settings for this page.";
      })
      .then(async (text) => {
        await queryClient.invalidateQueries({ queryKey: TERM_PUSH_KEY });
        setMine(registered());
        setSaid(text ?? "");
        setBusy(false);
      });
  };
  const switchOn = (finished: boolean): void => {
    const key = query.data?.public_key;
    if (key === undefined) return;
    // No await before `turnOn`: the browser's question belongs to the click.
    run(async () => void (await turnOn(key, finished, quiet !== undefined)));
  };
  /** The choice is this browser's; the daemon has a copy while it sends messages here. */
  const setAlways = (on: boolean): void => {
    const key = query.data?.public_key;
    run(async () => {
      const was = alwaysRings();
      keepAlways(on);
      if (!known || mine === null || key === undefined) return;
      try {
        await turnOn(key, mine.finished, true);
      } catch (e) {
        keepAlways(was);
        throw e;
      }
    });
  };

  const usable = support === "ok" && query.data !== undefined;
  const others = (devices ?? []).filter((d) => d.id !== mine?.id);
  return (
    <section aria-labelledby={headingId} data-testid="settings-push">
      <h3 id={headingId} className="settings__h3">With kb closed</h3>
      <label>
        <input
          type="checkbox"
          data-testid="settings-push-on"
          checked={known}
          disabled={busy || !usable}
          onChange={(e) => (e.target.checked ? switchOn(false) : run(turnOff))}
        />{" "}
        Send this device a message when a terminal needs me
      </label>
      {known && mine !== null ? (
        <>
          <p>
            <label>
              <input
                type="checkbox"
                data-testid="settings-push-finished"
                checked={mine.finished}
                disabled={busy || !usable}
                onChange={(e) => switchOn(e.target.checked)}
              />{" "}
              Also when an agent finished its turn
            </label>
          </p>
          <p>
            <button
              type="button"
              data-testid="settings-push-test"
              disabled={busy}
              onClick={() =>
                run(async () => {
                  const tested = await testPush(mine.id);
                  const { outcome, status } = tested;
                  if (outcome === "refused") return `${TEST_SAID.refused} (${status ?? "no reason given"}).`;
                  if (outcome !== "accepted" || !tested.quiet || quiet === undefined) return TEST_SAID[outcome];
                  return TEST_SAID.accepted + quietNow(quiet.to);
                })
              }
            >
              Send a test
            </button>
          </p>
        </>
      ) : null}
      <p className="muted" data-testid="settings-push-caption">
        {support === "ok"
          ? "It comes a few seconds after the question, unless you answered it meanwhile. It says the terminal's name and project, or less if you chose so above, never what is asked, and is encrypted for this device: the service of the browser's maker that delivers it cannot read it."
          : CANNOT[support]}
        {query.isError ? " The list of devices could not be read." : ""}
      </p>
      {quiet !== undefined ? (
        <QuietHours quiet={quiet} always={alwaysRings()} busy={busy} run={run} onAlways={setAlways} />
      ) : null}
      <p role="status" data-testid="settings-push-said">
        {said}
      </p>
      {others.length > 0 ? (
        <>
          <p>{mine === null ? "Devices that get messages:" : "Other devices that get messages:"}</p>
          <ul data-testid="settings-push-devices">
            {others.map((d) => (
              <li key={d.id}>
                {d.name}, since {new Date(d.created_unix * 1000).toLocaleDateString()}
                {d.always && quiet?.on === true ? ", rings also in the quiet hours" : ""}{" "}
                <button
                  type="button"
                  disabled={busy}
                  aria-label={`Remove ${d.name}`}
                  onClick={() => run(() => removePush(d.id))}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>
        </>
      ) : null}
    </section>
  );
}
