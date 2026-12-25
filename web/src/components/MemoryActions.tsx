import { useCallback, useState } from "react";
import { forgetMemory } from "../api/client";
import { useConfirm } from "./ConfirmProvider";
import { toast } from "../lib/toast";

// Forget, wherever it is offered: the desktop strip (`MemoryActions` below), the phone's More sheet and the hygiene
// queue. It asks first (invariant #32: `useConfirm` is the one destructive prompt) and reports a failure as a toast,
// never silently.
export function useForgetMemory(
  kb: string,
  id: string,
  title: string,
  onForgotten: () => void,
): () => Promise<void> {
  const confirm = useConfirm();
  return useCallback(async () => {
    const ok = await confirm({
      title: "Forget this memory?",
      body: `Forget \u201c${title}\u201d? It will no longer be recalled.`,
      confirmLabel: "Forget",
      danger: true,
    });
    if (!ok) return;
    try {
      await forgetMemory(kb, id);
      onForgotten();
    } catch (e) {
      toast.err(e instanceof Error ? e.message : String(e));
    }
  }, [confirm, kb, id, title, onForgotten]);
}

// Net-new memory mutations (not part of CommentsPanel, which is
// iframe-coupled). M7 ships `forget`. MI-W3.2b added the one daemon-owned
// rewrite route memory metadata now has (salience — see
// `routes/memory.tsx`'s `SalienceEdit`, wired inline on the /memory row,
// not here); merge-via-supersede is still a follow-up.
export default function MemoryActions({
  kb,
  id,
  title,
  onForgotten,
  tabIndex,
}: {
  kb: string;
  id: string;
  title: string;
  onForgotten: () => void;
  tabIndex: number;
}) {
  const [busy, setBusy] = useState(false);
  const forget = useForgetMemory(kb, id, title, onForgotten);

  return (
    <div className="memory-actions">
      <button
        type="button"
        className="kb-mem__act"
        data-testid="memory-forget"
        disabled={busy}
        title="Forget this memory: agents no longer get it"
        tabIndex={tabIndex}
        onClick={async () => {
          setBusy(true);
          await forget();
          setBusy(false);
        }}
      >
        Forget
      </button>
    </div>
  );
}
