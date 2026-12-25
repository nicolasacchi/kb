import type { ReactElement } from "react";
import { Icon } from "@kb/ui/icons";

/** The Refresh of the plan limits and of "Who used it". */
export function RefreshButton({ busy, onClick, testId }: { busy: boolean; onClick: () => void; testId: string }): ReactElement {
  return (
    // Not `disabled` while it reads: it keeps the focus it has.
    <button type="button" className="kb-limits__btn" data-testid={testId} aria-disabled={busy || undefined} onClick={busy ? undefined : onClick}>
      <Icon.Refresh aria-hidden="true" width={14} height={14} />
      <span>{busy ? "Reading" : "Refresh"}</span>
    </button>
  );
}
