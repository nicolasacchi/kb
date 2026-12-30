import { useState } from "react";
import Panel from "../library/Panel";

export type FoundChoiceOption = { value: string; label: string };

// One choice of the page Search (When, Project, Board): a button that says what is chosen, and behind it the list. The
// Library's panel on a computer, its bottom sheet on a phone. A press chooses and closes.
export default function FoundChoice({
  name,
  any,
  value,
  options,
  onPick,
  phone,
  note,
}: {
  name: string;
  /** What no choice is called: "Any time". */
  any: string;
  value: string | null;
  options: readonly FoundChoiceOption[];
  onPick: (value: string | null) => void;
  phone: boolean;
  /** Said over the list, when it could not be read. */
  note?: string;
}) {
  const [open, setOpen] = useState(false);
  // What the address asks for is always in the list, also when the list does not know it.
  const known = value === null || options.some((o) => o.value === value);
  const all: { value: string | null; label: string }[] = [
    { value: null, label: any },
    ...(known ? [] : [{ value, label: value ?? "" }]),
    ...options,
  ];
  const chosen = all.find((o) => o.value === value)?.label ?? any;
  const id = `kb-search-${name.toLowerCase()}`;
  return (
    <Panel
      id={id}
      title={name}
      open={open}
      onClose={() => setOpen(false)}
      phone={phone}
      trigger={
        <button
          type="button"
          className={`kb-lib__btn kb-search__choice${value === null ? "" : " is-on"}`}
          aria-haspopup="dialog"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          <span className="kb-search__choice-text">
            {name}: {chosen}
          </span>
        </button>
      }
    >
      {note && <p className="kb-search__quiet">{note}</p>}
      <div className="kb-lib__picks" role="group" aria-label={name}>
        {all.map((o) => (
          <button
            key={o.value ?? ""}
            type="button"
            className={`kb-lib__pick${o.value === value ? " is-on" : ""}`}
            aria-pressed={o.value === value}
            dir="auto"
            onClick={(e) => {
              // The list goes away with the press; the keyboard goes back to its button.
              e.currentTarget.closest(".kb-lib__anchor")?.querySelector<HTMLElement>("[aria-haspopup]")?.focus();
              setOpen(false);
              onPick(o.value);
            }}
          >
            {o.label}
          </button>
        ))}
      </div>
    </Panel>
  );
}
