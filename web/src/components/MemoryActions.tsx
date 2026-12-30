import { useCallback } from "react";
import { forgetMemory } from "../api/client";
import { useConfirm } from "./ConfirmProvider";
import { toast } from "../lib/toast";

/** The question before a memory is forgotten, wherever it is asked. */
export const FORGET_WORDS = {
  title: "Forget this memory?",
  body: "Claude and omp will no longer get it.",
  confirmLabel: "Forget",
  danger: true,
} as const;

/** Forget one memory. It asks first (invariant #32) and says so when it did not work. */
export function useForgetMemory(
  kb: string,
  id: string,
  title: string,
  onForgotten: () => void,
): () => Promise<void> {
  const confirm = useConfirm();
  return useCallback(async () => {
    const ok = await confirm({ ...FORGET_WORDS, body: `${title}. ${FORGET_WORDS.body}` });
    if (!ok) return;
    try {
      await forgetMemory(kb, id);
      toast.ok("Forgotten.");
      onForgotten();
    } catch (e) {
      toast.err(e instanceof Error ? e.message : String(e));
    }
  }, [confirm, kb, id, title, onForgotten]);
}
