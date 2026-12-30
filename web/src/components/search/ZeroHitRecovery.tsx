// What stands where nothing was found: one sentence that is true, and at most one button, the most useful one. What was
// late or did not answer is named under it by its own group; what is only near in meaning is behind one line there
// (routes/search.tsx). kb never searches other words than were typed: it only asks.

export type ZeroHitRecoveryProps = {
  /** Something was late or gave no answer, so "nothing" is said only of the rest. */
  partial: boolean;
  /** There are no words, only filters. */
  browse?: boolean;
  /** What narrows the search now, and what takes it all away. */
  choices?: { label: string; onClear: () => void };
  /** The question with one word written as the documents write it. */
  near: string | null;
  onNear: (words: string) => void;
};

export default function ZeroHitRecovery({ partial, browse = false, choices, near, onNear }: ZeroHitRecoveryProps) {
  const nothing = browse ? "Nothing here has all these filters" : `Nothing with these words${choices ? " and these choices" : ""}`;
  return (
    <div className="kb-zero">
      <p className="kb-zero__say" role="status">
        {nothing}
        {partial ? " in what answered" : ""}.
      </p>
      {choices ? (
        <button type="button" className="kb-lib__btn" onClick={choices.onClear}>
          {choices.label}
        </button>
      ) : near ? (
        <button type="button" className="kb-lib__btn" onClick={() => onNear(near)}>
          Search “{near}”?
        </button>
      ) : null}
    </div>
  );
}
