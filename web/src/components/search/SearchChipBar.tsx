import { Icon } from "@kb/ui/icons";

export type Chip = { key: string; label: string; onRemove: () => void };

// The filters in force, so the panel can stay closed: one press takes one away, "Clear filter" all of them. The route
// makes the chips from the address, which the panel reads too, so the two cannot disagree. The Library's looks.
export default function SearchChipBar({ chips, onClearAll }: { chips: Chip[]; onClearAll: () => void }) {
  if (chips.length === 0) return null;
  return (
    <div className="kb-lib__active" role="group" aria-label="Filters in force">
      {chips.map((c) => (
        <button key={c.key} type="button" className="kb-lib__chip is-on" aria-label={`Remove filter: ${c.label}`} onClick={c.onRemove}>
          {c.label}
          <Icon.X aria-hidden />
        </button>
      ))}
      <button type="button" className="kb-lib__clear" onClick={onClearAll}>
        Clear filter
      </button>
    </div>
  );
}
