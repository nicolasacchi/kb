// What stands where nothing was found: one sentence that is true, and under it one more thing, the most useful one. What
// was late or did not answer is named under it by its own group; what is only near in meaning is behind one line there
// (routes/search.tsx). kb never searches other words than were typed: it only asks.
//
// The second thing comes from the daemon a moment later (hooks/useSearchWords.ts). Its place is always kept, so nothing
// under it moves, whatever comes.

export type ZeroHitRecoveryProps = {
  /** Something was late or gave no answer, so "nothing" is said only of the rest. */
  partial: boolean;
  /** There are no words, only filters. */
  browse?: boolean;
  /** What narrows the search now, and what takes it all away. */
  choices?: { label: string; onClear: () => void };
  /** The answer about the words is still on its way. */
  waiting: boolean;
  /** The question with the nearest words that are there. */
  near: string | null;
  /** Which word is the one that finds nothing. */
  say: string | null;
  onNear: (words: string) => void;
};

export default function ZeroHitRecovery({ partial, browse = false, choices, waiting, near, say, onNear }: ZeroHitRecoveryProps) {
  const nothing = browse ? "Nothing here has all these filters" : `Nothing with these words${choices ? " and these choices" : ""}`;
  return (
    <div className="kb-zero">
      <p className="kb-zero__say" role="status">
        {nothing}
        {partial ? " in what answered" : ""}.
      </p>
      <div className="kb-zero__next" aria-live="polite">
        {waiting ? null : near !== null ? (
          <NearButton near={near} onNear={onNear} />
        ) : say !== null ? (
          <p className="kb-zero__why">{say}</p>
        ) : choices ? (
          <button type="button" className="kb-lib__btn" onClick={choices.onClear}>
            {choices.label}
          </button>
        ) : null}
      </div>
    </div>
  );
}

function NearButton({ near, onNear }: { near: string; onNear: (words: string) => void }) {
  return (
    <button type="button" className="kb-lib__btn" title={near} onClick={() => onNear(near)}>
      Search “{near}”?
    </button>
  );
}

/** The same at the end of a list of one or two: which word finds nothing, and the word that is there. */
export function WordNowhere({ say, near, onNear }: { say: string | null; near: string | null; onNear: (words: string) => void }) {
  if (say === null && near === null) return null;
  return (
    <div className="kb-zero">
      {say !== null && <p className="kb-zero__why">{say}</p>}
      {near !== null && <NearButton near={near} onNear={onNear} />}
    </div>
  );
}
