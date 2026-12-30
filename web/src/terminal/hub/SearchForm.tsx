// SEARCH - the field and its button, as the Terminals page and the Worklog show them. It searches on Enter or on
// the button, never on a key; what is asked, and what came of it, belongs to the page.

import type { FormEvent, ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { SEARCH_TEXT_MAX } from "../../api/termSearch";
import "./hubSearch.css";

export function SearchForm({
  label,
  value,
  testId,
  autoFocus = false,
  onChange,
  onSubmit,
}: {
  /** What is searched: the name of the form, of the field and the words in it. */
  label: string;
  value: string;
  /** Prefix of the two test hooks, `-input` and `-go`. */
  testId: string;
  autoFocus?: boolean;
  onChange: (value: string) => void;
  onSubmit: () => void;
}): ReactElement {
  return (
    <form
      className="kb-hubfind__form"
      role="search"
      aria-label={label}
      onSubmit={(e: FormEvent) => {
        e.preventDefault();
        onSubmit();
      }}
    >
      <input
        type="search"
        className="kb-hubfind__input"
        data-testid={`${testId}-input`}
        aria-label={label}
        placeholder={label}
        value={value}
        maxLength={SEARCH_TEXT_MAX}
        autoFocus={autoFocus}
        autoComplete="off"
        autoCapitalize="off"
        autoCorrect="off"
        spellCheck={false}
        enterKeyHint="search"
        onChange={(e) => onChange(e.target.value)}
      />
      <button type="submit" className="kb-hubfind__go" data-testid={`${testId}-go`}>
        <Icon.Search aria-hidden="true" />
        <span>Search</span>
      </button>
    </form>
  );
}
