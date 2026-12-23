// GSPA2 — the door to the Preview. A guest chooses the size and the nesting of the text, and the Markdown renderer
// is recursive over the tree it builds, so the Preview is never drawn for a text past the bounds in `previewRefusal`
// (it says so and points at the Source), and a renderer that throws anyway is caught here: the page, its Pause
// buttons and the Source view stay.

import ErrorBoundary from "../../ErrorBoundary";
import { PREVIEW_FAILED_TEXT, PREVIEW_TOO_LARGE_TEXT, previewRefusal } from "../../../lib/guestBoard";
import { GuestPreview } from "./GuestPreview";

export function PreviewPane({ source, resetKey }: { source: string; resetKey: string }) {
  if (previewRefusal(source) !== null) {
    return (
      <p className="kb-guests__quiet" data-testid="guests-preview-refused">
        {PREVIEW_TOO_LARGE_TEXT}
      </p>
    );
  }
  return (
    <ErrorBoundary
      label="guest preview"
      resetKey={resetKey}
      fallback={
        <p className="kb-guests__quiet" role="status" data-testid="guests-preview-failed">
          {PREVIEW_FAILED_TEXT}
        </p>
      }
    >
      <GuestPreview source={source} />
    </ErrorBoundary>
  );
}

export default PreviewPane;
