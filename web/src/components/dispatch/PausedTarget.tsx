// BPH-S3 — the dispatch board's answer to a send that met a paused target: a "Paused" chip, the sentence
// that says why nothing was delivered, and the two taps (design 9.5). `refused:target-pausing` and
// `refused:target-resuming` are retry states: they get the chip and the words, never the button (the
// daemon says retry). The text is the act's own scrubbed body, kept on the card; Resume and send replays it
// as an ordinary operator send once the target is live and bound again. Never an auto-resume.

import { useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { sendAct, type DispatchAct } from "../../api/dispatch";
import { toast } from "../../lib/toast";
import { termsQueryOptions } from "../../terminal/useTerms";
import { pauseCopy } from "../../terminal/pause/pauseCopy";
import { resumeAndSend } from "../../terminal/pause/resumeAndSend";
import { runResume } from "../../terminal/pause/usePause";
import "../../terminal/pause/pause.css";

export type PausedTargetState = "paused" | "pausing" | "resuming";

/** The paused-target refusal a derived act state names, or null. */
export function pausedTargetState(state: string): PausedTargetState | null {
  if (state === "refused:target-paused") return "paused";
  if (state === "refused:target-pausing") return "pausing";
  if (state === "refused:target-resuming") return "resuming";
  return null;
}

const SENDABLE = new Set(["send", "reply"]);

/** Nothing (and no hook, so no query client is needed) unless the act met a paused target. */
export function PausedTarget({ act, canAct }: { act: DispatchAct; canAct: boolean }): ReactElement | null {
  const st = pausedTargetState(act.state);
  if (st === null) return null;
  return <PausedTargetCard act={act} canAct={canAct} st={st} />;
}

function PausedTargetCard({
  act,
  canAct,
  st,
}: {
  act: DispatchAct;
  canAct: boolean;
  st: PausedTargetState;
}): ReactElement {
  const qc = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [dismissed, setDismissed] = useState(false);
  const text = act.body?.scrubbed;
  const offer = st === "paused" && canAct && !dismissed && SENDABLE.has(act.kind) && typeof text === "string" && text !== "";
  const go = async (): Promise<void> => {
    if (busy || typeof text !== "string") return;
    setBusy(true);
    try {
      const out = await resumeAndSend(
        {
          resume: (id) => runResume(qc, id),
          listTerms: () => qc.fetchQuery({ ...termsQueryOptions, staleTime: 0 }),
          send: (to, t) => sendAct(to, t),
          sleep: (ms) => new Promise<void>((r) => setTimeout(r, ms)),
          now: () => Date.now(),
        },
        { termId: act.to?.term_id, sid: act.to?.session_id, text },
      );
      void qc.invalidateQueries({ queryKey: ["dispatch"] });
      void qc.invalidateQueries({ queryKey: ["terms"] });
      if (out.ok) return;
      if (out.why === "resume") toast.err(pauseCopy.couldNotResume(out.detail ?? ""));
      else if (out.why === "timeout") toast.err(`${pauseCopy.dispatchTargetPaused} The text is kept here.`);
      else toast.err(`could not send: ${out.detail ?? out.why}`);
    } catch (e) {
      toast.err(`could not resume and send: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  return (
    <span className="kb-dispatch__paused" data-testid="dispatch-paused" data-paused-state={st}>
      <span className="kb-pause__chip" data-testid="dispatch-paused-chip">
        {pauseCopy.dispatchChip}
      </span>
      <span className="kb-dispatch__paused-note">{pauseCopy.dispatchTargetPaused}</span>
      {offer ? (
        <>
          <button type="button" className="kb-pause__btn" data-testid="dispatch-resume-send" disabled={busy} onClick={() => void go()}>
            {pauseCopy.resumeAndSend}
          </button>
          <button type="button" className="kb-pause__btn" data-testid="dispatch-not-now" disabled={busy} onClick={() => setDismissed(true)}>
            {pauseCopy.notNow}
          </button>
        </>
      ) : null}
    </span>
  );
}
