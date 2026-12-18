// TERMLEFT - the Left confirm with its per-terminal "do not ask again" box.
//
// The checkbox rides inside the shared confirm's `body` (a ReactNode), so the
// shared ConfirmProvider/ConfirmModal stay untouched; a ref carries the box
// state back to the caller once the dialog resolves.

import { useRef, type ReactNode } from "react";
import type { ConfirmOptions } from "../../components/ConfirmProvider";
import type { ConfirmCopy } from "./guards";
import { setLeftSuppressed } from "./lineFact";

export const LEFT_NOASK_LABEL = "Do not ask again for this terminal";

function LeftBody(props: { text: string; box: { checked: boolean } }): ReactNode {
  const ref = useRef(props.box);
  return (
    <>
      <p>{props.text}</p>
      <label className="kb-drive__noask">
        <input
          type="checkbox"
          data-testid="kb-drive-left-noask"
          defaultChecked={false}
          onChange={(e) => {
            ref.current.checked = e.currentTarget.checked;
          }}
        />{" "}
        {LEFT_NOASK_LABEL}
      </label>
    </>
  );
}

/**
 * Ask the Left confirm for `termId`. Confirming with the box ticked records the
 * suppression; cancelling records nothing. Resolves like `confirm`.
 */
export async function confirmLeft(
  confirm: (opts: ConfirmOptions) => Promise<boolean>,
  copy: ConfirmCopy,
  termId: string,
): Promise<boolean> {
  const box = { checked: false };
  const ok = await confirm({
    title: copy.title,
    body: <LeftBody text={copy.body} box={box} />,
    confirmLabel: copy.confirmLabel,
    danger: copy.danger,
  });
  if (ok && box.checked) setLeftSuppressed(termId);
  return ok;
}

/** Ask for `copy`: the checkbox variant only for a Left key, the plain copy otherwise (`/bg`). */
export function askGuard(
  confirm: (opts: ConfirmOptions) => Promise<boolean>,
  copy: ConfirmCopy,
  termId: string,
  key: string | null,
): Promise<boolean> {
  return key === "Left" ? confirmLeft(confirm, copy, termId) : confirm(copy);
}
