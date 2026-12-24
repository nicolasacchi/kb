// FUTERMFIT — the ONE take/release helper, shared by the desktop bar and the
// phone dock (invariant #30: one home per action).
//
// The grid ruling: the web outranks a local `kb-term attach`, and between two
// web clients the latest explicit Fit wins. So there is NO confirm when the
// grid is free, owned by the web, or owned by a local attach; a confirm is
// kept only for an owner of any other class. Every outcome is said once, to
// the caller's status line; a failure also raises a toast (#32).
//
// `take-size` comes from an explicit Fit click or a text-size step; from the
// reader entering or leaving full screen in this window (and closing from it);
// once from launching the terminal from this window; and, while the web owns
// the grid or nobody does, from the reader resizing the window, opening,
// closing or shrinking the side panels, and once when a terminal is opened or
// switched to in this window. Focusing a terminal never takes the grid, a
// reconnect does not, and nothing that merely moves the view (a banner, the
// find bar, the status chip) does.
//
// A take is either a CLICK (Fit to window, a text-size step, Fit to phone) or AUTOMATIC (every
// other cause above; `GridControls.tsx` decides when). The automatic one is
// the same action with three differences, all here: it never asks (an owner of
// another class keeps the grid, and the status line says who and how to take
// it), a failure is said and never toasted, and a take that would not change
// the grid the session has is not sent. One that only FOLLOWS the window is
// narrower still: it takes the grid only from the web or from nobody, and it
// says nothing at all, whether it took the grid, left it with a local attach
// or another owner, or failed (the Fit icon's mark is what tells the reader
// that the grid does not match the window). From the web means from this
// browser, or from one that is gone: a size that another browser chose stays
// while that one has the terminal open.
//
// An UNKNOWN owner (the list cannot vouch for the grid the stream shows) is
// never a free grid: it may be a local attach, whose keys stop while the web
// owns the grid, or a client of another class. No automatic take is sent on
// it (the caller waits for the owner to be known), and a click asks first, as
// it does for an owner of another class.

import { toast } from "../lib/toast";
import { DriveError, releaseSize, takeSize, type Drive } from "./phone/driveApi";
import { WEB_OWNER, ownerClass, ownerLabel } from "./gridOwner";

export interface GridCtx {
  drive: Drive;
  /** The grid's owner right now: null is free, undefined is UNKNOWN (never treated as free). */
  owner: string | null | undefined;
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
  /** The grid follows the window (a resize, a side panel, a first live): only one this browser chose or nobody holds, in silence. */
  follow?: boolean;
}

/** What the status line says when an automatic take leaves the grid with its owner. */
export function ownedSentence(owner: string | null): string {
  return `The grid is owned by ${ownerLabel(owner)}; Fit to window takes it.`;
}

function fail(say: (message: string) => void, e: unknown, quiet: boolean): void {
  // A 409 `grid-owned` is the runner's own sentence: shown verbatim, no toast.
  if (e instanceof DriveError && e.status === 409) {
    say(e.detail);
    return;
  }
  const detail = e instanceof DriveError ? e.detail : "Could not reach the terminal";
  say(detail);
  if (!quiet) toast.err(detail);
}

const silent = (): void => {};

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
  const unknown = ctx.owner === undefined;
  const cls = ownerClass(ctx.owner);
  // A take that follows the window says nothing, whatever comes of it.
  const say = auto?.follow ? silent : ctx.say;
  if (auto) {
    if (auto.current && auto.current.cols === dims.cols && auto.current.rows === dims.rows) return false;
    // Nobody can say whose grid this is: nothing is taken by itself.
    if (unknown) return false;
    if (auto.follow && (cls === "local" || cls === "elsewhere" || cls === "other")) return false;
    if (cls === "other") {
      say(ownedSentence(ctx.owner ?? null));
      return false;
    }
  } else if (cls === "other" || unknown) {
    const ok = await ctx.drive.confirm({ title: copy.title, body: TAKE_CONFIRM_BODY, confirmLabel: copy.confirmLabel });
    if (!ok) return false;
  }
  try {
    const grid = await takeSize(ctx.drive, dims.cols, dims.rows);
    // The runner's answer is authoritative (it may clamp); ours is the fallback.
    const set = { cols: grid.cols ?? dims.cols, rows: grid.rows ?? dims.rows };
    ctx.sized?.(set);
    const size = `${set.cols}x${set.rows}`;
    say(cls === "local" ? `Took the grid from the local attach; it now watches (${size}).` : `Grid set to ${size}.`);
    ctx.owned?.(grid.owner ?? WEB_OWNER);
    ctx.refresh();
    return true;
  } catch (e) {
    fail(say, e, auto !== undefined);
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
    fail(ctx.say, e, false);
    ctx.refresh();
    return false;
  }
}
