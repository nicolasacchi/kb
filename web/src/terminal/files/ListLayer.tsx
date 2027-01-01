// A large layer with a list of files: all files of the project, and the files to add from kb. On a computer the file
// that is opened stands at the right of the list; on a phone it opens over it (`fileOpen.tsx`), and closing it comes
// back to the row.

import { useId, useLayoutEffect, useRef, type ReactElement, type ReactNode } from "react";
import { useTermLayer } from "../phone/useSheetHistory";
import { RailClock } from "./railShared";
import { Said } from "./Said";
import "../rail/shared/railLists.css";
import "./listLayer.css";

/** A modal dialog takes Back by itself where the browser has CloseWatcher; two takers would be one too many. */
export const takesBack = (): boolean => "CloseWatcher" in window;

/** What scrolls the list: a small picture is loaded once its row is near the visible part of it. */
export const LIST_SCROLLER = ".kb-listlayer__list";

export function ListLayer({ title, head, phone, file, onClose, testId, children }: { title: string; head?: ReactNode; phone: boolean; /** The open file. */ file: ReactElement | null; onClose: () => void; testId: string; children: ReactNode }): ReactElement {
  const id = useId();
  const layer = useRef<HTMLDialogElement>(null);
  useTermLayer(!takesBack(), onClose);
  useLayoutEffect(() => {
    const el = layer.current;
    const before = document.activeElement;
    if (el !== null && !el.open) el.showModal();
    return () => {
      el?.close();
      if (before instanceof HTMLElement) before.focus({ preventScroll: true });
    };
  }, []);
  return (
    <dialog
      ref={layer}
      className="kb-listlayer"
      data-testid={testId}
      data-phone={phone ? "" : undefined}
      aria-labelledby={id}
      onCancel={(e) => {
        e.preventDefault();
        onClose();
      }}
      onClose={(e) => {
        if (e.target === e.currentTarget && !e.currentTarget.open) onClose();
      }}
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
      onKeyDown={(e) => {
        // No key pressed here reaches the page behind.
        e.stopPropagation();
        if (e.key !== "Escape") return;
        e.preventDefault();
        onClose();
      }}
    >
      <header className="kb-listlayer__head">
        <h3 className="kb-listlayer__title" id={id}>
          {title}
        </h3>
        {head}
        <button type="button" className="kb-panel__btn" data-testid={`${testId}-close`} onClick={onClose}>
          Close
        </button>
      </header>
      <div className="kb-listlayer__body">
        <div className="kb-listlayer__list kb-rlist">
          <RailClock>{children}</RailClock>
        </div>
        {phone || file !== null ? file : <p className="kb-listlayer__none">Choose a file to read it here.</p>}
      </div>
      <Said />
    </dialog>
  );
}
