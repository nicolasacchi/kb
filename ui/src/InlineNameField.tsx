// DK-U0b - a small name field with Enter to confirm and Escape to cancel (replaces window.prompt). Only those
// two keys are consumed; every other key propagates, because bare keys belong to the app's dispatcher. Enter is
// ignored while an IME composition is active. Blur does nothing.

import { useId, useState, type KeyboardEvent } from "react";
import "./inlinenamefield.css";

export interface InlineNameFieldProps {
  /** The accessible name of the input. */
  label: string;
  value?: string;
  defaultValue?: string;
  /** Called on every edit when the field is controlled. */
  onChange?: (v: string) => void;
  placeholder?: string;
  onConfirm: (name: string) => void;
  onCancel: () => void;
  confirmLabel?: string;
  autoFocus?: boolean;
  /** Return an error text to block confirm, or null. */
  validate?: (v: string) => string | null;
  className?: string;
}

export function InlineNameField({
  label,
  value,
  defaultValue = "",
  onChange,
  placeholder,
  onConfirm,
  onCancel,
  confirmLabel = "Save",
  autoFocus = true,
  validate,
  className,
}: InlineNameFieldProps) {
  const [inner, setInner] = useState(defaultValue);
  const text = value ?? inner;
  const errId = useId();
  const trimmed = text.trim();
  const error = trimmed ? (validate?.(trimmed) ?? null) : null;

  const confirm = () => {
    if (!trimmed || (validate && validate(trimmed))) return;
    onConfirm(trimmed);
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      if (e.nativeEvent.isComposing) return;
      e.preventDefault();
      e.stopPropagation();
      confirm();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      onCancel();
    }
  };

  return (
    <span className={className ? `kb-namefield ${className}` : "kb-namefield"}>
      <input
        type="text"
        className="kb-namefield__input"
        aria-label={label}
        aria-invalid={error ? true : undefined}
        aria-describedby={error ? errId : undefined}
        placeholder={placeholder}
        value={text}
        autoFocus={autoFocus}
        onChange={(e) => {
          setInner(e.target.value);
          onChange?.(e.target.value);
        }}
        onKeyDown={onKeyDown}
      />
      <button type="button" className="kb-namefield__go" disabled={!trimmed || !!error} onClick={confirm}>
        {confirmLabel}
      </button>
      {error ? (
        <span id={errId} role="alert" className="kb-namefield__error">
          {error}
        </span>
      ) : null}
    </span>
  );
}
