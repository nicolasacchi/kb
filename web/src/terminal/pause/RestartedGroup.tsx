// The terminals that were open when the machine restarted or its user logged out, at the top of the Terminals page: what happened, one button
// that brings them all back, and each of them as an ordinary row with its own Resume.

import { useId, type ReactElement, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import type { HubRow } from "../hub/termHub";
import { pauseCopy } from "./pauseCopy";
import { resumeAllTargets } from "./pauseModel";
import { reopenAll, useReopening } from "./reopenAll";
import "./pause.css";

export function RestartedGroup({
  rows,
  busy,
  onRemoveAll,
  children,
}: {
  rows: readonly HubRow[];
  /** The page is removing rows. */
  busy: boolean;
  onRemoveAll: () => void;
  /** The rows, as the page draws them. */
  children: ReactNode;
}): ReactElement {
  const qc = useQueryClient();
  const reopening = useReopening();
  const titleId = useId();
  const targets = resumeAllTargets(rows);
  return (
    <section className="kb-pause__restarted" data-testid="hub-restarted" aria-labelledby={titleId}>
      <div className="kb-pause__restarthead">
        <h2 className="kb-pause__restarttitle" id={titleId}>
          <Icon.Refresh aria-hidden="true" width={16} height={16} />
          <span>{pauseCopy.groupRestarted(rows.length)}</span>
        </h2>
        {targets.length > 0 || reopening !== null ? (
          <button
            type="button"
            className="kb-pause__resume"
            data-testid="hub-reopen-all"
            // Not `disabled`: it keeps the focus it has.
            aria-disabled={reopening !== null || undefined}
            onClick={() => void reopenAll(qc, targets)}
          >
            <Icon.Play aria-hidden="true" width={14} height={14} />
            <span>
              {reopening === null
                ? pauseCopy.reopenAll(targets.length)
                : pauseCopy.reopening(reopening.done, reopening.total)}
            </span>
          </button>
        ) : null}
        <button
          type="button"
          className="kb-pause__btn"
          data-testid="hub-restarted-remove"
          disabled={busy || reopening !== null}
          onClick={onRemoveAll}
        >
          {pauseCopy.dropRestarted}
        </button>
      </div>
      <p className="kb-pause__muted">{pauseCopy.restartNote}</p>
      <ul className="kb-hub__list">{children}</ul>
    </section>
  );
}
