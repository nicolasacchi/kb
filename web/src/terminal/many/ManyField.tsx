// The text of a message to several terminals: on the Terminals page, and under the answers that are compared.

import type { ReactElement } from "react";

export function ManyField({
  text,
  readOnly,
  phone,
  label,
  placeholder,
  hintId,
  rows,
  testId,
  onText,
  onSend,
  onEscape,
}: {
  text: string;
  readOnly: boolean;
  phone: boolean;
  label: string;
  placeholder: string;
  hintId: string;
  rows: number;
  testId: string;
  onText: (text: string) => void;
  onSend: () => void;
  onEscape: () => void;
}): ReactElement {
  return (
    <textarea
      className="kb-many__text"
      data-testid={testId}
      aria-label={label}
      aria-describedby={hintId}
      placeholder={placeholder}
      rows={rows}
      enterKeyHint={phone ? "enter" : "send"}
      spellCheck
      value={text}
      readOnly={readOnly}
      onChange={(e) => onText(e.target.value)}
      onKeyDown={(e) => {
        // A key that chooses a word of an input method is not meant for the page.
        if (e.nativeEvent.isComposing) return;
        if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          onEscape();
          return;
        }
        // As in the composer: on a phone's keyboard, which has no Shift+Enter, Enter is a new line.
        const plain = !phone && !e.shiftKey && !e.altKey;
        if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey || plain)) return;
        e.preventDefault();
        // A held Enter must not try the refused ones again by itself.
        if (!e.repeat) onSend();
      }}
    />
  );
}
