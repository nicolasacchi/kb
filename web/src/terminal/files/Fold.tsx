// A part of the Files tab that stays closed until it is wanted. Its content is on the page only while it is open, so
// a closed one asks for nothing (`@kb/ui/Disclosure` mounts a closed body).

import type { ReactElement, ReactNode } from "react";

export function Fold({ title, open, onOpen, testId, children }: { title: string; open: boolean; onOpen: (open: boolean) => void; testId: string; children: ReactNode }): ReactElement {
  return (
    <details
      className="kb-filesrail__fold"
      open={open}
      data-testid={testId}
      // The browser opens one by itself too (find in page).
      onToggle={(e) => {
        if (e.target === e.currentTarget && e.currentTarget.open !== open) onOpen(e.currentTarget.open);
      }}
    >
      <summary
        className="kb-filesrail__summary"
        onClick={(e) => {
          e.preventDefault();
          onOpen(!open);
        }}
      >
        {title}
      </summary>
      {open ? children : null}
    </details>
  );
}
