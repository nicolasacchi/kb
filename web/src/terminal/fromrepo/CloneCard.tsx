// One repository that is fetched for a new project: how far it is, and what can be done about it. The same card in
// the launcher and on the Terminals page, where it is found again after the launcher was closed.

import { useEffect, useRef, useState, type MouseEvent, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useSettledClick } from "../launches/rowGuards";
import { newKey } from "../owncopy/useOwnCopy";
import { actOnClone, type CloneAct, type TermClone } from "./clonesApi";
import { cloneLine, mayBeSmaller, repoRefusal } from "./cloneWords";
import { useClonesCount } from "./clonesCount";
import { dropClone, putClone, useClones, CLONES_KEY } from "./useClones";
import "./fromRepo.css";

export interface CloneCardProps {
  clone: TermClone;
  /** Another one took its place. */
  onAgain?: (clone: TermClone) => void;
  /** It was put away. */
  onClosed?: () => void;
}

export function CloneCard({ clone: c, onAgain, onClosed }: CloneCardProps): ReactElement {
  const qc = useQueryClient();
  const [doing, setDoing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  // One key for each that may follow this one, however often it has to be asked for.
  const next = useRef({ whole: newKey(), latest: newKey() });
  // The buttons change under the finger when it is done.
  const counts = useSettledClick([{ id: `${c.key} ${c.state} ${mayBeSmaller(c) ? "large" : ""}` }]);

  const act = (what: CloneAct) => (e: MouseEvent) => {
    if (doing || !counts(e)) return;
    setDoing(true);
    setRefusal(null);
    actOnClone(c.key, what)
      .then(
        (now) => {
          if (what.do === "seen") {
            dropClone(qc, c.key);
            onClosed?.();
            return;
          }
          putClone(qc, now, what.do === "again" ? c.key : undefined);
          if (now.key !== c.key) onAgain?.(now);
        },
        (err: unknown) => setRefusal(repoRefusal(err)),
      )
      .finally(() => setDoing(false));
  };
  const again = (latest: boolean) => act({ do: "again", new_key: latest ? next.current.latest : next.current.whole, latest });

  const making = c.state === "making";
  const button = (id: string, label: string, onClick: (e: MouseEvent) => void) => (
    <button key={id} type="button" className="kb-launch__btn" data-testid={`clone-${id}`} aria-disabled={doing} onClick={onClick}>
      {label}
    </button>
  );
  return (
    <section className="kb-fromrepo__card" aria-label={`Project from ${c.label}`} data-testid="clone-card" data-state={c.state}>
      <p className="kb-fromrepo__name">
        <strong>
          <bdi>{c.label}</bdi>
        </strong>
      </p>
      {making && <progress className="kb-fromrepo__bar" aria-label={`Fetching ${c.label}`} max={100} value={c.percent} />}
      <p role={c.state === "failed" || c.not_started !== undefined ? "alert" : undefined} className="kb-fromrepo__line" data-testid="clone-line">
        {cloneLine(c)}
      </p>
      {making && <p className="kb-launch__lead">You can close this. kb goes on and starts the session when it is there.</p>}
      {mayBeSmaller(c) && <p className="kb-launch__lead">It is large. The latest version alone is smaller: it lacks only what was before it.</p>}
      {refusal !== null && (
        <p role="alert" className="kb-launch__err" data-testid="clone-refusal">
          {refusal}
        </p>
      )}
      <div className="kb-launch__actions">
        {making && button("stop", "Stop", act({ do: "stop" }))}
        {c.state === "failed" && button("again", "Try again", again(false))}
        {mayBeSmaller(c) && button("latest", "Only the latest version", again(true))}
        {c.state === "made" && !c.waits && c.term === undefined && button("start", "Start it", act({ do: "start" }))}
        {!making && !(c.state === "made" && c.waits) && button("close", "Close", act({ do: "seen" }))}
      </div>
    </section>
  );
}

/** On the Terminals page: every one that has no session yet. */
export function CloneNews(): ReactElement | null {
  const qc = useQueryClient();
  const count = useClonesCount();
  const clones = useClones(count > 0);
  // Another page began one, or one is over.
  useEffect(() => {
    if (count > 0) void qc.invalidateQueries({ queryKey: CLONES_KEY });
  }, [qc, count]);
  const shown = count === 0 ? [] : (clones ?? []).filter((c) => c.term === undefined);
  if (shown.length === 0) return null;
  return (
    <div className="kb-fromrepo__news" data-testid="clone-news">
      {shown.map((c) => (
        <CloneCard key={c.key} clone={c} />
      ))}
    </div>
  );
}
