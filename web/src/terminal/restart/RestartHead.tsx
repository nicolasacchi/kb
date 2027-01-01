// The head of the box: what was open and when, one sentence on where things stand, a bar with a piece for each
// terminal, and the one button for all with its two neighbours.

import type { ReactElement } from "react";
import { useSettled } from "./useRestart";
import { cellOf, type AllAct, type BoxRow, type Head } from "./restartModel";

export function RestartHead({
  titleId,
  head,
  failure,
  rows,
  all,
  onAll,
  choosing,
  onChoosing,
  leave,
}: {
  titleId: string;
  head: Head;
  failure: string | null;
  /** In the order of the page. */
  rows: readonly BoxRow[];
  all: AllAct;
  onAll: () => void;
  choosing: boolean;
  onChoosing: () => void;
  /** "Not now", or "Done" while the first button does something else; null: neither now. */
  leave: { label: string; onPress: () => void } | null;
}): ReactElement {
  const settled = useSettled(all.kind);
  const off = all.kind === "wait" || all.kind === "none";
  return (
    <>
      <h2 className="kb-rbox__title" id={titleId}>
        {head.title}
      </h2>
      {head.when === "" ? null : <p className="kb-rbox__muted">{head.when}</p>}
      {head.memory === "" ? null : <p className="kb-rbox__muted">{head.memory}</p>}
      <p className="kb-rbox__say" role="status" data-testid="restart-say">
        {head.say}
      </p>
      {failure === null ? null : (
        <p className="kb-rbox__failure" role="alert">
          {failure}
        </p>
      )}
      <div className="kb-rbox__cells" aria-hidden="true">
        {rows.map((r) => (
          <i key={r.at.id} data-cell={cellOf(r.at)} />
        ))}
      </div>
      <div className="kb-rbox__acts">
        <button
          type="button"
          className="kb-rbox__all"
          data-testid="restart-all"
          data-kind={all.kind}
          // Not `disabled`: it keeps the focus it has while terminals come back.
          aria-disabled={off || undefined}
          onClick={() => {
            if (!off && settled()) onAll();
          }}
        >
          {all.label}
        </button>
        <button type="button" className="kb-rbox__btn" data-testid="restart-choose" aria-pressed={choosing} onClick={onChoosing}>
          Choose
        </button>
        <button
          type="button"
          className="kb-rbox__btn kb-rbox__leave"
          data-testid="restart-leave"
          // Its place is kept, so nothing moves when it comes and goes.
          data-off={leave === null || undefined}
          disabled={leave === null}
          onClick={leave?.onPress}
        >
          {leave?.label ?? "Done"}
        </button>
      </div>
    </>
  );
}
