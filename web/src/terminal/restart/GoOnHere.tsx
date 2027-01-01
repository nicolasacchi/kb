// The line on the page of one terminal that a restart of the machine closed, once it is open again: it stopped in the
// middle, and the button tells its agent to go on. It stands where the card had its "Reopen", and goes when it was
// told. It wears the box of the messages that wait (`prompts/whenDone.css`), so the grid keeps its size.

import type { ReactElement } from "react";
import "../prompts/whenDone.css";
import { isBeingTold } from "./restartModel";
import { useRestartPress, useRestartRow, useSettled } from "./useRestart";

export function GoOnHere({ termId, place }: { termId: string; place: "foot" | "over" }): ReactElement | null {
  const at = useRestartRow(termId);
  const { press, failure } = useRestartPress();
  const settled = useSettled(at?.go_on === true ? "go-on" : "wait");
  if (at === null || at.step !== "open") return null;
  const telling = isBeingTold(at);
  const unsure = at.told === "unsure";
  if (!at.go_on && !telling && !unsure) return null;
  const stood = at.was === "command" ? "It had a command running when the machine stopped." : "It was at work when the machine stopped.";
  return (
    <section className={`kb-whendone kb-whendone--${place}`} aria-label="After the restart" data-testid="go-on-here">
      <div className="kb-whendone__box">
        <div className="kb-whendone__mark">
          <p className="kb-whendone__note kb-whendone__note--stop" role="status">
            {failure ?? (unsure ? "It was not told to go on: look here." : stood)}
          </p>
          {unsure ? null : (
            <button
              type="button"
              className="kb-whendone__btn"
              data-testid="go-on-here-press"
              aria-disabled={telling || undefined}
              onClick={() => {
                if (!telling && settled()) void press("go-on", [termId]);
              }}
            >
              {telling ? "Telling it" : "Go on"}
            </button>
          )}
        </div>
      </div>
    </section>
  );
}
