// BINDFIX — the labels for a PRESUMED session binding (the server's cwd guess,
// `session_hint`). The chip sits in the pane header; the caption sits at the top
// of every rail tab that reads the guessed session. Text only: both say it is a
// guess until the harness reports, and neither carries the session id.

import type { ReactElement } from "react";
import "./bindingChip.css";

export const PRESUMED_LABEL = "Session linked by folder";
export const PRESUMED_TITLE =
  "A guess: a session in the same folder with the same harness. It stays a guess until the harness reports in.";
export const PRESUMED_CAPTION = "Linked by folder: a guess until the harness reports. Nothing here is sent to it.";

export function BindingChip(): ReactElement {
  return (
    <span className="kb-term-binding" data-testid="binding-presumed" title={PRESUMED_TITLE}>
      {PRESUMED_LABEL}
    </span>
  );
}

/** One muted line for a rail tab; `className` is that tab's own muted-text class. */
export function PresumedCaption({ className }: { className?: string }): ReactElement {
  return (
    <p className={className} data-testid="binding-caption" role="note">
      {PRESUMED_CAPTION}
    </p>
  );
}
