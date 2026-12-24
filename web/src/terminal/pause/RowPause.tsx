// BPH-S3 — the pause bits of one hub row: the Resume button (paused and killed rows), the warn-window
// note with its Keep button (a live row about to pause), and the "Keep running" mark. Each is small and
// self-contained so the hub row stays one component; the verbs live in `usePauseActions` (one home each).

import type { ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermRow } from "../../api/terms";
import { useNowTick } from "../../hooks/useNowTick";
import { pauseCopy } from "./pauseCopy";
import { isPausingNow, pausingSecsLeft } from "./pauseModel";
import { resumeAndReport, usePauseActions } from "./usePause";
import "./pause.css";

/** The one Resume button: idempotent, same id, same URL; a refusal is a toast naming the typed reason. */
export function ResumeButton({
  term,
  className = "kb-pause__resume",
  label = pauseCopy.resume,
}: {
  term: Pick<TermRow, "id">;
  className?: string;
  label?: string;
}): ReactElement {
  const actions = usePauseActions();
  const busy = actions.busy.has(term.id);
  const onClick = (): Promise<void> => resumeAndReport(actions, term.id);
  return (
    <button type="button" className={className} data-testid="hub-resume" disabled={busy} onClick={() => void onClick()}>
      <Icon.Play aria-hidden="true" width={14} height={14} />
      <span>{busy ? pauseCopy.resuming : label}</span>
    </button>
  );
}

/**
 * `Pausing in 18 s to free memory` + Keep, for a live row inside its warn window; nothing otherwise. A row
 * with no `pausing` fact renders nothing and mounts no hook (no tick, no query client), so a hub row that
 * is not about to pause costs nothing and needs no provider.
 */
export function PausingNote({ term }: { term: Pick<TermRow, "id" | "pausing"> }): ReactElement | null {
  if (term.pausing === undefined) return null;
  return <PausingNoteLive term={term} />;
}

function PausingNoteLive({ term }: { term: Pick<TermRow, "id" | "pausing"> }): ReactElement | null {
  const now = useNowTick(1000);
  const actions = usePauseActions();
  const left = pausingSecsLeft(term, now);
  if (isPausingNow(term)) {
    // The stop is in flight (a manual pause, or the warn window is over): no Keep, nothing to decide.
    return (
      <span className="kb-pause__pausing" data-testid="hub-pausing" data-phase="pausing">
        {pauseCopy.pausing}
      </span>
    );
  }
  if (left === null) return null;
  return (
    <span className="kb-pause__pausing" data-testid="hub-pausing" data-phase="planned">
      <span>{pauseCopy.pausingIn(left)}</span>
      <button
        type="button"
        className="kb-pause__keep"
        data-testid="hub-keep"
        disabled={actions.busy.has(term.id)}
        onClick={() => void actions.keep(term.id, true)}
      >
        {pauseCopy.keep}
      </button>
    </span>
  );
}

/** The "Keep running" mark, in words (never an icon alone). */
export function KeepMark({ term }: { term: Pick<TermRow, "keep_running" | "ended"> }): ReactElement | null {
  if (term.keep_running !== true || term.ended !== undefined) return null;
  return (
    <span className="kb-pause__keepmark" data-testid="hub-keepmark">
      {pauseCopy.keepRunning}
    </span>
  );
}
