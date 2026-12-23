// FUTERMLIST — the End action, its button and the per-host controls. Shared by the terminal page,
// the hub's row actions and `TerminalSlot` (one home for the action, #30). PHUI-TERM: the phone
// sheet's old <select> switcher is gone (the title bar's icon button replaced it).
//
// End = `useConfirm` (#32), then ONE `POST /api/terms/{id}/kill` through the
// terminal-tier helper. The client never marks a terminal ended: the exit frame
// and the `term.ended` SSE do. A failure is `toast.err` and leaves everything as
// it was. Close elsewhere stays a plain detach.

import { useCallback, useRef, useState, type ReactElement } from "react";
import type { TermRow } from "../api/terms";
import { killTerm } from "../api/terms";
import { toast } from "../lib/toast";
import { useConfirmOptional } from "./ConfirmProvider";
import { pauseCopy } from "../terminal/pause/pauseCopy";

export type EndTarget = {
  termId: string;
  harness: string;
  cwd?: string | null;
  /// The holder is gone: the action is "Remove" (clears the leftover row).
  stale?: boolean;
  /// The process already exited (the pane is dead): "Remove" clears the ended
  /// entry and its exit status. `stale` wins when both are set.
  ended?: boolean;
  /// BPH-S3: the row is paused to free memory (or stopped by the out-of-memory killer) and is still
  /// resumable: Remove says that the conversation stays in Sessions.
  paused?: boolean;
};

/** The confirm-then-kill action. `null` outside a confirm host (nothing to end with). */
export function useEndTerm(onEnded?: () => void): {
  end: (t: EndTarget) => Promise<void>;
  pending: boolean;
  available: boolean;
} {
  const confirm = useConfirmOptional();
  const [pending, setPending] = useState(false);
  const busy = useRef(false);
  const end = useCallback(
    async (t: EndTarget): Promise<void> => {
      if (!confirm || busy.current) return;
      busy.current = true;
      setPending(true);
      try {
        const where = t.cwd ? ` in ${t.cwd}` : "";
        const ok = await confirm(
          t.paused === true && !t.stale
            ? { title: pauseCopy.removeTitle, body: pauseCopy.removeBody, confirmLabel: pauseCopy.removeConfirm }
            : t.ended && !t.stale
            ? {
                title: "Remove ended terminal",
                body: `The ${t.harness} session${where} has ended. This clears the ended entry and its exit status from the list.`,
                confirmLabel: "Remove",
              }
            : t.stale
            ? {
                title: "Remove terminal",
                body: `No process holds this ${t.harness} terminal${where} any more. This clears the leftover entry.`,
                confirmLabel: "Remove",
              }
            : {
                title: "End terminal",
                body: `Ends the ${t.harness} session${where}: its process stops and the terminal cannot be reopened. Close only disconnects.`,
                confirmLabel: "End terminal",
              },
        );
        if (!ok) return;
        try {
          await killTerm(t.termId);
          onEnded?.();
        } catch (e) {
          toast.err(`could not end the terminal: ${e instanceof Error ? e.message : String(e)}`);
        }
      } finally {
        busy.current = false;
        setPending(false);
      }
    },
    [confirm, onEnded],
  );
  return { end, pending, available: confirm !== null };
}

/** The End button (also Remove for a stale row). Renders nothing without a confirm host. */
export function EndTerminalButton({
  target,
  className = "kb-term__btn",
  onEnded,
}: {
  target: EndTarget;
  className?: string;
  onEnded?: () => void;
}): ReactElement | null {
  const { end, pending, available } = useEndTerm(onEnded);
  if (!available) return null;
  return (
    <button
      type="button"
      className={`${className} kb-term__end`}
      data-testid="kb-term-end"
      disabled={pending}
      onClick={() => void end(target)}
    >
      {target.stale || target.ended ? "Remove" : "End"}
    </button>
  );
}

/**
 * The End control a host draws ABOVE a panel, where the panel has no End of its own (a landscape phone's shell
 * bar). (DK-TERM-A: the desktop terminal page no longer renders it. The desktop panel's End is a danger row of
 * its More menu and the phone's is the More sheet's last row; both ask the host's `useEndTerm` through the
 * panel's `onRequestEnd`, so there is still one confirm and one kill.)
 */
export function TerminalControls({
  target,
  className,
  onEnded,
}: {
  target: EndTarget;
  className?: string;
  /// After a successful End (a list host refreshes its rows; the SSE bridge does too).
  onEnded?: () => void;
}): ReactElement {
  return <EndTerminalButton target={target} className={className} onEnded={onEnded} />;
}

export function cwdBase(cwd: string | null | undefined): string {
  if (typeof cwd !== "string") return "";
  const parts = cwd.split("/").filter((p) => p !== "");
  return parts.length ? (parts[parts.length - 1] as string) : cwd;
}

/** A terminal the operator can still reach (not a dead/stale leftover). */
export function isLive(r: Pick<TermRow, "pane_dead" | "stale"> & { ended?: unknown }): boolean {
  return !r.pane_dead && !r.stale && r.ended === undefined;
}
