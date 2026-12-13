// DISP14 — who sent an act: the stored label (`operator` or `claimed`, never
// "verified"; claimed is amber) and the harness plus session id.

import type { DispatchAct } from "../../api/dispatch";
import { senderParts } from "../../lib/dispatchBoard";

export function SenderChip({ act }: { act: DispatchAct }) {
  const { label, who } = senderParts(act);
  return (
    <span className="kb-dispatch__sender" data-testid="dispatch-sender">
      <span
        className={`kb-dispatch__chip kb-dispatch__chip--${label}`}
        data-label={label}
        title={
          label === "claimed"
            ? "claimed: the sender named itself; kb did not verify it"
            : "operator: an action you took in this app"
        }
      >
        {label}
      </span>
      <span className="kb-dispatch__who">{who}</span>
    </span>
  );
}

export default SenderChip;
