// A turn that failed, and a terminal that goes on by itself after one (`terminal/go_on.rs`): the daemon says so on
// the terminal's row, and writes one fixed sentence for the operator where he turned that on. Here are the words and
// the switch.

import { useCallback, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { currentDaemonBase } from "../../api/base";
import type { TermGoOn } from "../../api/generated/TermGoOn";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "../../api/terms";
import { clockText } from "../../lib/unsaved";
import { toast } from "../../lib/toast";

/** The agents whose hook says that a turn failed. */
export const saysThatItFailed = (harness: string): boolean => harness === "claude" || harness === "omp";

export const GO_ON_LABEL = "Go on by itself";
export const GO_ON_OFF_LABEL = "Do not go on by itself";
export const GO_ON_TITLE = "After a limit of the plan or an error of the service, kb writes \u201cContinue where you stopped.\u201d for you";

/** What the row says of a turn that failed. */
export interface StopNote {
  /** Short, for a chip. */
  label: string;
  text: string;
  /** The one thing to decide, or null when only a look helps. */
  offer: "on" | "off" | "again" | null;
}

export function stopNote(go: TermGoOn | undefined, nowMs: number): StopNote | null {
  const stop = go?.stop;
  if (go === undefined || stop === undefined) return null;
  const limit = stop.why === "limit";
  const until = stop.until_unix === undefined ? "" : ` until ${clockText(stop.until_unix, nowMs)}`;
  const what = limit ? `Limit reached${until}` : "Stopped on an error";
  const why = limit ? `The limit of the plan is reached${until}.` : "The turn ended with an error.";
  if (stop.next_unix !== undefined) {
    const next = stop.next_unix * 1000 <= nowMs ? "goes on soon" : `goes on at ${clockText(stop.next_unix, nowMs)}`;
    return { label: `${what}, ${next}`, text: `${why} It ${next} by itself.`, offer: "off" };
  }
  if (stop.why === "other") return { label: what, text: `${why} It does not pass by itself: look in the terminal.`, offer: null };
  if (!go.on) return { label: what, text: why, offer: "on" };
  return { label: what, text: `${why} kb told it to go on ${stop.tries === 1 ? "once" : `${stop.tries} times`}, and it did not help.`, offer: "again" };
}

/** The switch of one terminal. `busy` while the daemon has not answered. */
export function useGoOnSwitch(termId: string): { busy: boolean; set: (on: boolean) => Promise<void> } {
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const set = useCallback(
    async (on: boolean): Promise<void> => {
      setBusy(true);
      try {
        const res = await fetch(`${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/go-on`, {
          method: on ? "PUT" : "DELETE",
          headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
        });
        if (!res.ok) throw await termsError(res);
        await qc.invalidateQueries({ queryKey: ["terms"] });
      } catch (e) {
        toast.err(`Not changed: ${e instanceof Error ? e.message : String(e)}`);
      } finally {
        setBusy(false);
      }
    },
    [qc, termId],
  );
  return { busy, set };
}
