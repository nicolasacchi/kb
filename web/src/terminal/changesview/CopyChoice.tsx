// "Changes in: main folder", and the other places to choose from. The terminal's own and the main folder stand first,
// then the copies with the newest commits; the rest comes with "Show all". Closed until it is pressed, and closed
// again by a choice.

import { useId, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermCopies } from "../../api/generated/TermCopies";
import type { TermCopy } from "../../api/generated/TermCopy";
import { useNowTick } from "../../hooks/useNowTick";
import { copyFacts, ownName, placeName } from "./copies";
import "./copyChoice.css";

/** So many copies are offered at first, beside the terminal's own and the main folder. */
export const COPIES_SHOWN = 5;

export interface CopyChoiceProps {
  copies: TermCopies | undefined;
  /** The one that is shown; null is the terminal's own folder. */
  copy: string | null;
  /** What it is called when the list does not have it (any more). */
  name?: string;
  onChoose: (copy: TermCopy) => void;
}

export function CopyChoice({ copies, copy, name, onChoose }: CopyChoiceProps): ReactElement {
  const now = useNowTick();
  const listId = useId();
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [all, setAll] = useState(false);
  const list = copies?.copies ?? [];
  const shown = (c: TermCopy): boolean => (copy === null ? c.own : c.id === copy);
  const here = list.find(shown);
  const label = copy === null ? ownName(copies) : here !== undefined ? placeName(here) : (name ?? "a copy that is not there now");
  const first = list.filter((c) => c.own || c.main);
  const rest = list.filter((c) => !c.own && !c.main);
  // The one that is shown is always among them.
  const offered = all ? rest : rest.filter((c, i) => i < COPIES_SHOWN || shown(c));

  const close = (): void => {
    setOpen(false);
    button.current?.focus();
  };
  const onKey = (e: KeyboardEvent): void => {
    if (e.key !== "Escape" || !open) return;
    e.preventDefault();
    e.stopPropagation();
    close();
  };
  return (
    <div className="kb-copychoice" data-testid="copy-choice" onKeyDown={onKey}>
      <button
        ref={button}
        type="button"
        className="kb-copychoice__btn"
        data-testid="copy-choice-open"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        title={here?.folder}
        onClick={() => setOpen(!open)}
      >
        <span className="kb-copychoice__label">
          Changes in: <strong>{label}</strong>
        </span>
        <Icon.Chevron aria-hidden="true" className={open ? "kb-copychoice__chev kb-copychoice__chev--open" : "kb-copychoice__chev"} />
      </button>
      {open ? (
        <div className="kb-copychoice__list" id={listId} role="group" aria-label="Show the changes in">
          {[...first, ...offered].map((c) => (
            <button
              key={c.id}
              type="button"
              className="kb-copychoice__item"
              data-testid="copy-choice-item"
              aria-pressed={shown(c)}
              title={c.folder}
              onClick={() => {
                close();
                if (!shown(c)) onChoose(c);
              }}
            >
              <span className="kb-copychoice__name">{placeName(c)}</span>
              <span className="kb-copychoice__facts">{copyFacts(c, now)}</span>
            </button>
          ))}
          {offered.length < rest.length ? (
            <button type="button" className="kb-copychoice__item" data-testid="copy-choice-all" onClick={() => setAll(true)}>
              Show all {rest.length} copies
            </button>
          ) : null}
          {all && copies !== undefined && copies.more > 0 ? <p className="kb-copychoice__facts">{copies.more} more are not listed.</p> : null}
        </div>
      ) : null}
    </div>
  );
}
