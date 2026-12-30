import { useEffect, useRef, useState, type FormEvent } from "react";
import { Icon } from "@kb/ui/icons";

export const SEARCH_FIELD = "Search documents, conversations and memories";

const TYPING_MS = 110;

// The field of the page Search. It keeps what is typed and writes it to the address after a short pause, so the
// address does not change at every letter. A change of the address from outside (Back, a saved search) comes into the
// field; the echo of the field's own writing does not.
export default function SearchInput({
  value,
  onChange,
  onEnter,
  onDown,
  phone = false,
}: {
  value: string;
  onChange: (next: string) => void;
  /** Enter or the button: these words are final, nothing waits for more of them. */
  onEnter?: (words: string) => void;
  /** Arrow down: the keyboard goes on to the results. */
  onDown?: () => void;
  /** On a phone the field does not take the focus over an existing question: it would raise the keyboard over the
   *  results. For the same reason it lets go of it when the search starts. */
  phone?: boolean;
}) {
  const [draft, setDraft] = useState(value);
  const inputRef = useRef<HTMLInputElement>(null);
  const onChangeRef = useRef(onChange);
  const lastWrittenRef = useRef(value);
  onChangeRef.current = onChange;

  useEffect(() => {
    if (value !== lastWrittenRef.current) {
      lastWrittenRef.current = value;
      setDraft(value);
    }
  }, [value]);

  useEffect(() => {
    if (phone && value) return;
    // A menu opened while this page was loading keeps the focus: without it, it would close.
    if (document.activeElement?.closest("[data-kb-menu-item], .kb-picker")) return;
    inputRef.current?.focus();
    // Mount only: a later query change must never steal focus.
  }, []);

  useEffect(() => {
    if (draft === value) return;
    const t = setTimeout(() => {
      lastWrittenRef.current = draft;
      onChangeRef.current(draft);
    }, TYPING_MS);
    return () => clearTimeout(t);
  }, [draft, value]);

  /** A deliberate act, not typing: written now. */
  const write = (next: string) => {
    lastWrittenRef.current = next;
    setDraft(next);
    onChangeRef.current(next);
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    onEnter?.(draft);
    if (draft !== value) write(draft);
    if (phone && draft.trim()) inputRef.current?.blur();
  };

  return (
    <form className="kb-lib__search kb-search__box" role="search" onSubmit={submit}>
      <Icon.Search aria-hidden="true" />
      <input
        ref={inputRef}
        type="search"
        enterKeyHint="search"
        className="kb-search__input"
        placeholder={SEARCH_FIELD}
        aria-label={SEARCH_FIELD}
        value={draft}
        onChange={(e) => setDraft(e.target.value)}
        onKeyDown={(e) => {
          if (e.nativeEvent.isComposing || e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
          if (e.key === "ArrowDown") {
            e.preventDefault();
            onDown?.();
          }
        }}
      />
      {draft !== "" && (
        <button
          type="button"
          className="kb-search__clear"
          aria-label="Clear the search"
          title="Clear the search"
          onClick={() => {
            write("");
            inputRef.current?.focus();
          }}
        >
          <Icon.X aria-hidden="true" />
        </button>
      )}
      <button type="submit" className="kb-lib__btn">
        Search
      </button>
    </form>
  );
}
