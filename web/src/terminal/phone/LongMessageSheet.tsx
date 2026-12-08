// PHIN3 - the "Long message" sheet: the same Composer (draft, quick replies, attach, the REST
// paste rules) hosted in an overlay above the dock while direct typing is on. It is a dock
// overlay, not a page sheet: the composer must keep focus and the sheet must never resize the
// Watch pane or the grid. Close, the scrim, Escape, the platform close request and a successful
// send all end here; the draft lives in the Composer's own storage, so it survives a close.

import type { KeyboardEvent, ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { IconBtn } from "./IconBtn";

export interface LongMessageSheetProps {
  onClose: () => void;
  children: ReactNode;
}

export function LongMessageSheet({ onClose, children }: LongMessageSheetProps) {
  useCloseRequest(true, onClose);
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    onClose();
  };
  return (
    <>
      <div className="kb-drive__long-scrim" data-testid="kb-drive-long-scrim" onPointerDown={onClose} aria-hidden="true" />
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        className="kb-drive__long"
        data-testid="kb-drive-long"
        role="dialog"
        aria-modal="false"
        aria-label="Long message"
        onKeyDown={onKeyDown}
      >
        <div className="kb-drive__long-head">
          <p className="kb-drive__long-title">Long message</p>
          <IconBtn
            tabIndex={-1}
            className="kb-drive__key"
            testId="kb-drive-long-close"
            label="Close long message"
            icon={<Icon.X aria-hidden="true" />}
            onPointerDown={(e) => {
              e.preventDefault();
              onClose();
            }}
            onMouseDown={(e) => e.preventDefault()}
          />
        </div>
        {children}
      </div>
    </>
  );
}
