// ATTACH - what is being uploaded into this terminal, with Cancel. Over the terminal's lower right corner, or
// (`inFlow`) a line of the phone's dock. It takes no room from the grid and never takes the focus.

import type { MouseEvent, PointerEvent, ReactElement } from "react";
import { displayName } from "../files/displayName";
import { cancelUploads, useUploadQueue } from "../files/uploadRunner";
import "./attach.css";

const keepFocus = (e: MouseEvent | PointerEvent): void => e.preventDefault();

export function AttachStatus({ termId, inFlow = false }: { termId: string; inFlow?: boolean }): ReactElement | null {
  const open = useUploadQueue(termId).items.filter((i) => i.status === "uploading" || i.status === "queued");
  if (open.length === 0) return null;
  const now = open.find((i) => i.status === "uploading") ?? open[0];
  const name = displayName(now.file.name);
  const pct = now.total > 0 ? Math.min(100, Math.floor((now.loaded / now.total) * 100)) : 0;
  const wait = open.length - 1;
  return (
    <div className={`kb-attach${inFlow ? " kb-attach--flow" : ""}`} data-testid="kb-attach-status">
      {/* The percent changes many times a second: only the file is announced. */}
      <span className="kb-attach__sr" role="status">
        {`Uploading ${name}`}
      </span>
      <span className="kb-attach__what" aria-hidden="true">
        <span className="kb-attach__name" dir="auto">
          {name}
        </span>
        <span className="kb-attach__pct">{`, ${pct} %`}</span>
      </span>
      {wait > 0 ? (
        <span className="kb-attach__wait" data-testid="kb-attach-wait">
          {wait === 1 ? "1 more waits" : `${wait} more wait`}
        </span>
      ) : null}
      <button
        type="button"
        className="kb-attach__cancel"
        data-testid="kb-attach-cancel"
        aria-label={wait > 0 ? "Cancel these uploads" : `Cancel the upload of ${name}`}
        onPointerDown={keepFocus}
        onMouseDown={keepFocus}
        onClick={() => cancelUploads(termId)}
      >
        Cancel
      </button>
    </div>
  );
}

/** Over a pane while a file is dragged over it. */
export function DropHint(): ReactElement {
  return (
    <div className="kb-attach-drop" data-testid="kb-attach-drop" aria-hidden="true">
      <span className="kb-attach-drop__text">Drop to put the file on this prompt</span>
    </div>
  );
}
