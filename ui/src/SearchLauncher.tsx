// DK-U0b - the search launcher: a button that looks like a field. Pure: it handles no key. The app's own
// dispatcher keeps the shortcut; `keys` is only the hint drawn inside.

import type { ReactNode } from "react";
import { Icon } from "./icons";
import { Keycap } from "./Keycap";
import "./searchlauncher.css";

export interface SearchLauncherProps {
  /** The placeholder-looking text. Ellipsised. */
  label: ReactNode;
  /** What the button does and its key, e.g. "open search (cmd-k)". Spoken AFTER the visible label, so someone who
   *  speaks the words they see reaches the button. */
  ariaLabel: string;
  /** A key hint, e.g. "Ctrl K". `Ctrl` becomes the Command glyph on an Apple platform. */
  keys?: string;
  title?: string;
  onClick?: () => void;
  className?: string;
  /** Extra attributes (`data-testid`, ...). */
  attrs?: Record<string, string>;
}

export function SearchLauncher({ label, ariaLabel, keys, title, onClick, className, attrs }: SearchLauncherProps) {
  return (
    <button
      type="button"
      className={className ? `kb-searchlauncher ${className}` : "kb-searchlauncher"}
      title={title}
      {...attrs}
      onClick={onClick}
    >
      <Icon.Search aria-hidden="true" />
      <span className="kb-searchlauncher__label">{label}</span>
      <span className="kb-searchlauncher__sr">{`, ${ariaLabel}`}</span>
      {keys ? <Keycap text={keys} platform decorative /> : null}
    </button>
  );
}
