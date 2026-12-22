// FUTERMFIT — the ONE take/release helper, shared by the desktop bar and the
// phone dock (invariant #30: one home per action).
//
// The grid ruling: the web outranks a local `kb-term attach`, and between two
// web clients the latest explicit Fit wins. So there is NO confirm when the
// grid is free, owned by the web, or owned by a local attach; a confirm is
// kept only for an owner of any other class. Every outcome is said once, to
// the caller's status line; a failure also raises a toast (#32).
//
// A take is either a CLICK (Fit to window, Fit to phone) or AUTOMATIC (the
// reader entered or left full screen in this window, or launched the terminal
// from it: `GridControls.tsx` states the rule). The automatic one is
// the same action with three differences, all here: it never asks (an owner of
// another class keeps the grid, and the status line says who and how to take
// it), a failure is said and never toasted, and a take that would not change
// the grid the stream shows is not sent.

import { toast } from "../lib/toast";
import { DriveError, releaseSize, takeSize, type Drive } from "./phone/driveApi";
import { WEB_OWNER, ownerClass, ownerLabel } from "./gridOwner";

export interface GridCtx {
  drive: Drive;
  /** The row's `grid_owner` right now (null: free). */
  owner: string | null;
  /** The status line (an `aria-live` element inside the panel; the phone caption). */
  say(message: string): void;
  /** The row changed: refresh the `["terms"]` list. */
  refresh(): void;
  /**
   * The runner's own answer to a take/release is authoritative for who owns the
   * grid now (`kb-term`, or nobody), independent of the `["terms"]` list. Optional:
   * a caller that has no owner display need not supply it.
   */
  owned?(owner: string | null): void;
  /**
   * The size the runner just set (its answer; it may have clamped ours). The
   * stream reports it only later, so until then this is the grid a next
   * automatic take must be compared with. Optional.
   */
  sized?(grid: { cols: number; rows: number }): void;
}

export interface ConfirmCopy {
  title: string;
  confirmLabel: string;
}

export const TAKE_CONFIRM_BODY = "Resizing rebuilds the screen for every viewer.";

/**
 * The automatic take's one difference in input: the grid the session has now
 * (null: unknown). That is the size of the last accepted take while the stream
 * has not reported it yet, else the grid the stream shows.
 */
export interface AutoTake {
  current: { cols: number; rows: number } | null;
}

/** What the status line says when an automatic take leaves the grid with its owner. */
export function ownedSentence(owner: string | null): string {
  return `The grid is owned by ${ownerLabel(owner)}; Fit to window takes it.`;
}

function fail(ctx: GridCtx, e: unknown, quiet: boolean): void {
  // A 409 `grid-owned` is the runner's own sentence: shown verbatim, no toast.
  if (e instanceof DriveError && e.status === 409) {
    ctx.say(e.detail);
    return;
  }
  const detail = e instanceof DriveError ? e.detail : "Could not reach the terminal";
  ctx.say(detail);
  if (!quiet) toast.err(detail);
}

/**
 * Take the grid at `dims`. True when the runner accepted it. `auto` makes it
 * the automatic take (see the header); absent, it is a click.
 */
export async function takeGrid(
  ctx: GridCtx,
  dims: { cols: number; rows: number },
  copy: ConfirmCopy,
  auto?: AutoTake,
): Promise<boolean> {
  const cls = ownerClass(ctx.owner);
  if (auto) {
    if (auto.current && auto.current.cols === dims.cols && auto.current.rows === dims.rows) return false;
    if (cls === "other") {
      ctx.say(ownedSentence(ctx.owner));
      return false;
    }
  } else if (cls === "other") {
    const ok = await ctx.drive.confirm({ title: copy.title, body: TAKE_CONFIRM_BODY, confirmLabel: copy.confirmLabel });
    if (!ok) return false;
  }
  try {
    const grid = await takeSize(ctx.drive, dims.cols, dims.rows);
    // The runner's answer is authoritative (it may clamp); ours is the fallback.
    const set = { cols: grid.cols ?? dims.cols, rows: grid.rows ?? dims.rows };
    ctx.sized?.(set);
    const size = `${set.cols}x${set.rows}`;
    ctx.say(cls === "local" ? `Took the grid from the local attach; it now watches (${size}).` : `Grid set to ${size}.`);
    ctx.owned?.(grid.owner ?? WEB_OWNER);
    ctx.refresh();
    return true;
  } catch (e) {
    fail(ctx, e, auto !== undefined);
    // A refusal may still mean the owner changed under us.
    ctx.refresh();
    return false;
  }
}

/** Give the grid back. Only meaningful while the web owns it (the caller shows the control then). */
export async function releaseGrid(ctx: GridCtx): Promise<boolean> {
  try {
    await releaseSize(ctx.drive);
    ctx.say("Released the grid.");
    ctx.owned?.(null);
    ctx.refresh();
    return true;
  } catch (e) {
    fail(ctx, e, false);
    ctx.refresh();
    return false;
  }
}
