// KNOW2 - what is set aside for this project, the newest press first: what is wrong or old and would have reached it,
// and what is not needed here. A row that is given again stays where it is until he comes back.

import { useMemo, type ReactElement } from "react";
import type { SetAsideMemory } from "../../../api/generated/SetAsideMemory";
import { ShortList } from "../shared/ShortList";
import { useDesk } from "./desk";
import { useHeldRows } from "./FindOrAdd";
import { fromAside, memKey } from "./knowledgeRows";
import { MemoryItem } from "./MemoryItem";
import { useAside } from "./useKnowledge";

/** A row and when kb said so: one that left the answer must not look newer than his own press on it. */
interface Read {
  m: SetAsideMemory;
  at: number;
}
const keyOf = ({ m }: Read): string => memKey(m);

export function SetAside({ onBack }: { onBack: () => void }): ReactElement {
  const { project } = useDesk();
  const q = useAside(project);
  const { data, dataUpdatedAt: at } = q;
  const now = useMemo(() => data?.memories.map((m): Read => ({ m, at })), [data, at]);
  const rows = useHeldRows("aside", now, keyOf);
  const total = q.data?.total ?? 0;
  return (
    <div
      className="kb-rlist__list"
      data-testid="kn-aside"
      onKeyDown={(e) => {
        if (e.key !== "Escape" || e.defaultPrevented) return;
        e.preventDefault();
        e.stopPropagation();
        onBack();
      }}
    >
      <button type="button" className="kb-panel__btn kb-know__back" data-act="back" onClick={onBack}>
        Back
      </button>
      <h3 className="kb-know__h">{project === null ? "Set aside" : `Set aside for ${project}`}</h3>
      {rows === undefined ? (
        q.isError ? (
          <p className="kb-know__line" role="alert">
            <span>Could not read the list.</span>
            <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="again" onClick={() => void q.refetch()}>
              Try again
            </button>
          </p>
        ) : (
          <p className="kb-rlist__empty">Loading</p>
        )
      ) : rows.length === 0 ? (
        <p className="kb-rlist__empty">Nothing is set aside.</p>
      ) : (
        <ShortList items={rows} keyOf={keyOf} testId="kn-aside-rows">
          {(r) => <MemoryItem m={fromAside(r.m)} asOf={r.at} />}
        </ShortList>
      )}
      {total > (rows?.length ?? total) ? <p className="kb-know__note">The newest {rows?.length} of {total}.</p> : null}
      {q.data?.degraded?.length ? <p className="kb-know__note">Some memories could not be read.</p> : null}
    </div>
  );
}
