import { useCallback, useState } from "react";
import { forgetMemory } from "../api/client";
import { useConfirm } from "./ConfirmProvider";
import { toast } from "../lib/toast";

// PH2-TRIAGE-A - the phone path of Forget. The desktop strip renders `MemoryActions` below; on a phone the strip is
// not rendered (the verb lives in the row's More sheet), so the sheet calls this instead. It asks first (invariant
// #32: `useConfirm` is the one destructive prompt) and reports a failure as a toast, never silently.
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
  onForgotten,
}: {
  kb: string;
  id: string;
  onForgotten: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  return (
    <div className="memory-actions">
      <button
        type="button"
        className="btn-ghost memory-forget"
        data-testid="memory-forget"
        disabled={busy}
        title="Forget this memory (deletes the artifact)"
        onClick={async () => {
          setBusy(true);
          setErr(null);
          try {
            await forgetMemory(kb, id);
            onForgotten();
          } catch (e) {
            setErr(String(e));
            setBusy(false);
          }
        }}
      >
        {busy ? "Forgetting…" : "Forget"}
      </button>
      {err && <span className="memory-actions__err">{err}</span>}
    </div>
  );
}
