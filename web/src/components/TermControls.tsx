// FUTERMLIST — the End action, its button and the per-host controls. Shared by the terminal page,
// and the hub's row actions (one home for the action, #30). PHUI-TERM: the phone
// sheet's old <select> switcher is gone (the title bar's icon button replaced it).
//
// End = `useConfirm` (#32), then ONE `POST /api/terms/{id}/kill` through the
// terminal-tier helper. The client never marks a terminal ended: the exit frame
// and the `term.ended` SSE do. A failure is `toast.err` and leaves everything as
// it was. Close elsewhere stays a plain detach.
//
// The action's words say what the click will do. "Remove" is only for a row that
// is already over: a pane the runner reported dead (the kill clears an entry) or a
// stale row (holder not answering), which is removed REAP-ONLY (BPH-A4): if the
// holder answers after all, nothing is ended and the row says it is alive. A live
// terminal only ever offers "End".

import { useCallback, useRef, useState, type ReactElement } from "react";
import type { TermRow } from "../api/terms";
import { NOT_STALE_MESSAGE, isNotStale, killTerm } from "../api/terms";
import { toast } from "../lib/toast";
import { useConfirmOptional, type ConfirmOptions } from "./ConfirmProvider";
import { openRunsOf } from "../terminal/convview/openRuns";
import { pauseCopy } from "../terminal/pause/pauseCopy";

export type EndTarget = {
  termId: string;
  /// The terminal's name, when it has one: harness and folder can be the same for two.
  name?: string;
  harness: string;
  cwd?: string | null;
  /// The holder does not answer. The action is "Remove", reap-only: a holder that answers is never ended by it.
  stale?: boolean;
  /// The runner reported the pane dead: "Remove" clears the ended entry and its exit
  /// status. It wins when both are set (a reported exit is a fact, a missed probe is not).
  ended?: boolean;
  /// BPH-S3: the row is paused to free memory (or stopped by the out-of-memory killer) and is still
  /// resumable: Remove says that the conversation stays in Sessions.
  paused?: boolean;
  /// What ending a live one loses, when its session is not saved (`unsavedLoss`).
  loss?: string | null;
};

/** RUNS: the small terminals under its answers go too, with their output. */
export const RUNS_END_TOO = "The commands that run under its answers end too.";

/** What a terminal that does not answer is, in one sentence, wherever its removal is confirmed. */
export const NOT_ANSWERING_END = "This terminal is not answering.";

/** The action's one word: "Remove" only for a row that is over (reported dead) or stale; a live row is "End". */
export function endWord(t: Pick<EndTarget, "stale" | "ended">): "End" | "Remove" {
  return t.ended === true || t.stale === true ? "Remove" : "End";
}

/** The confirm a kill of this target asks with. */
export function endConfirm(t: EndTarget): ConfirmOptions {
  const what = `${t.harness} session${t.cwd ? ` in ${t.cwd}` : ""}`;
  // BPH-S3: a paused (or out-of-memory) row has no holder, so it is also `stale`; its own copy comes first.
  if (t.paused === true) {
    return { title: pauseCopy.removeTitle, body: pauseCopy.removeBody, confirmLabel: pauseCopy.removeConfirm };
  }
  if (t.ended === true) {
    return {
      title: "Remove ended terminal",
      body: `${t.name ? `“${t.name}” (${what})` : `The ${what}`} has ended. This clears the ended entry and its exit status from the list.`,
      confirmLabel: "Remove",
    };
  }
  if (t.stale === true) {
    return {
      title: "Remove terminal",
      body: `${t.name ? `“${t.name}”. ` : ""}${NOT_ANSWERING_END} This clears its leftover entry; if the terminal turns out to be running, it is left alone.`,
      confirmLabel: "Remove",
    };
  }
  return {
    title: "End terminal",
    body: `Ends ${t.name ? `“${t.name}” (${what})` : `the ${what}`}: its process stops and the terminal cannot be reopened. Close only disconnects.${t.loss ? ` ${t.loss}` : ""}`,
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
        const ask = endConfirm(t);
        // The runner closes them with it.
        const withRuns = openRunsOf(t.termId) > 0 && t.stale !== true && t.ended !== true;
        const ok = await confirm(withRuns ? { ...ask, body: `${ask.body} ${RUNS_END_TOO}` } : ask);
        if (!ok) return;
        try {
          // A stale row is removed reap-only: a holder that answers is never ended by it.
          await killTerm(t.termId, undefined, { reapOnly: t.stale === true });
          onEnded?.();
        } catch (e) {
          if (isNotStale(e)) {
            toast.err(NOT_STALE_MESSAGE);
            onEnded?.();
            return;
          }
          toast.err(`Could not end the terminal: ${e instanceof Error ? e.message : String(e)}`);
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

/** The End button (Remove for a pane reported dead or a stale row). Renders nothing without a confirm host. */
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

export function cwdBase(cwd: string | null | undefined): string {
  if (typeof cwd !== "string") return "";
  const parts = cwd.split("/").filter((p) => p !== "");
  return parts.length ? (parts[parts.length - 1] as string) : cwd;
}

/** A terminal the operator can still reach (not a dead/stale leftover). */
export function isLive(r: Pick<TermRow, "pane_dead" | "stale"> & { ended?: unknown }): boolean {
  return !r.pane_dead && !r.stale && r.ended === undefined;
}
