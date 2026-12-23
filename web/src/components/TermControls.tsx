// FUTERMLIST — the End action, its button and the per-host controls. Shared by the terminal page,
// the hub's row actions and `TerminalSlot` (one home for the action, #30). PHUI-TERM: the phone
// sheet's old <select> switcher is gone (the title bar's icon button replaced it).
//
// End = `useConfirm` (#32), then ONE `POST /api/terms/{id}/kill` through the
// terminal-tier helper. The client never marks a terminal ended: the exit frame
// and the `term.ended` SSE do. A failure is `toast.err` and leaves everything as
// it was. Close elsewhere stays a plain detach.
//
// The action's words say what the kill will do. "Remove" is only for a pane the
// runner reported dead: nothing runs there, the kill clears an entry. A terminal
// that is merely not answering (stale) may be alive, so its action is "End" and
// its confirm says so: the same kill ends it when it is.

import { useCallback, useRef, useState, type ReactElement } from "react";
import type { TermRow } from "../api/terms";
import { killTerm } from "../api/terms";
import { toast } from "../lib/toast";
import { useConfirmOptional, type ConfirmOptions } from "./ConfirmProvider";

export type EndTarget = {
  termId: string;
  /// The terminal's name, when it has one: harness and folder can be the same for two.
  name?: string;
  harness: string;
  cwd?: string | null;
  /// The holder does not answer. Nobody knows whether it runs: the action is "End", with that truth.
  stale?: boolean;
  /// The runner reported the pane dead: "Remove" clears the ended entry and its exit
  /// status. It wins when both are set (a reported exit is a fact, a missed probe is not).
  ended?: boolean;
};

/** What a kill does to a terminal that does not answer. One sentence, wherever such a kill is confirmed. */
export const NOT_ANSWERING_END = "This terminal is not answering. If it is still running, this ends it.";

/** The action's one word: "Remove" only for a pane reported dead. */
export function endWord(t: Pick<EndTarget, "stale" | "ended">): "End" | "Remove" {
  return t.ended === true ? "Remove" : "End";
}

/** The confirm a kill of this target asks with. */
export function endConfirm(t: EndTarget): ConfirmOptions {
  const what = `${t.harness} session${t.cwd ? ` in ${t.cwd}` : ""}`;
  if (t.ended === true) {
    return {
      title: "Remove ended terminal",
      body: `${t.name ? `“${t.name}” (${what})` : `The ${what}`} has ended. This clears the ended entry and its exit status from the list.`,
      confirmLabel: "Remove",
    };
  }
  if (t.stale === true) {
    return {
      title: "End terminal",
      body: `${t.name ? `“${t.name}”. ` : ""}${NOT_ANSWERING_END} If it is not, this clears its leftover entry.`,
      confirmLabel: "End terminal",
    };
  }
  return {
    title: "End terminal",
    body: `Ends ${t.name ? `“${t.name}” (${what})` : `the ${what}`}: its process stops and the terminal cannot be reopened. Close only disconnects.`,
    confirmLabel: "End terminal",
  };
}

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
        const ok = await confirm(endConfirm(t));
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

/** The End button (Remove for a pane reported dead). Renders nothing without a confirm host. */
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
      {endWord(target)}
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

export function cwdBase(cwd: string): string {
  const parts = cwd.split("/").filter((p) => p !== "");
  return parts.length ? (parts[parts.length - 1] as string) : cwd;
}

/** A terminal the operator can still reach (not a dead/stale leftover). */
export function isLive(r: Pick<TermRow, "pane_dead" | "stale">): boolean {
  return !r.pane_dead && !r.stale;
}
