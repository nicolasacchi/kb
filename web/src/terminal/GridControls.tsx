// FUTERMFIT — the Fit / Release controls of the desktop panel bar. Both are
// explicit clicks: opening the panel, resizing the window and focusing it
// never reach `take-size` (the panel's own resize observer refits the FONT
// only). Outcomes go to the panel's status line through `say`.

import { useMemo, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useConfirm } from "../components/ConfirmProvider";
import { fitWindowDims, type WindowMeasure } from "./fitWindow";
import { ownerClass } from "./gridOwner";
import { releaseGrid, takeGrid, type GridCtx } from "./takeGrid";
import type { Drive } from "./phone/driveApi";

type ConfirmFn = ReturnType<typeof useConfirm>;

export interface GridControlsProps {
  termId: string;
  harness: string;
  /** The viewer id the tap's hello named for this socket (null from an older tap). */
  viewer: string | null;
  /** The row's `grid_owner` (null/absent: free). */
  owner: string | null;
  /** The host's box at the loaded font; null while it cannot be measured. */
  measureWindow: () => WindowMeasure | null;
  say: (message: string) => void;
  /** Runs right before the window is measured (the panel scrolls itself into view). */
  onBeforeFit?: () => void;
  /** The runner's answer to a take (`kb-term`) or a release (null): the owner now. */
  onOwner?: (owner: string | null) => void;
  onTook?: () => void;
}

/** The two grid verbs as plain actions, for a host that draws them itself (the desktop More menu). */
export interface GridActions {
  fit: () => Promise<void>;
  release: () => Promise<void>;
  busy: boolean;
  /** The web owns the grid: Release is offered. */
  canRelease: boolean;
}

/**
 * `confirm` comes from the caller: the bar's `GridControls` reads the required host (`useConfirm`), the panel's
 * menu reads the optional one (a phone panel mounts without a confirm host and never draws this menu), and a
 * null confirm refuses to take or release the grid rather than acting without asking.
 */
export function useGridActions(props: GridControlsProps, confirmFn: ConfirmFn | null): GridActions {
  const { termId, harness, viewer, owner, measureWindow, say, onOwner, onTook, onBeforeFit } = props;
  const confirm: ConfirmFn = confirmFn ?? (async () => false);
  const queryClient = useQueryClient();
  const [busy, setBusy] = useState(false);
  const ctx = useMemo<GridCtx>(
    () => ({
      drive: { termId, harness, viewer, confirm } as Drive,
      owner,
      say,
      owned: onOwner,
      refresh: () => void queryClient.invalidateQueries({ queryKey: ["terms"] }),
    }),
    [termId, harness, viewer, confirm, owner, say, onOwner, queryClient],
  );

  const fit = async (): Promise<void> => {
    onBeforeFit?.();
    const dims = fitWindowDims(measureWindow());
    if (dims === null) {
      say("Cannot measure the window yet.");
      return;
    }
    setBusy(true);
    try {
      const took = await takeGrid(ctx, dims, { title: "Fit the terminal to this window?", confirmLabel: "Fit to window" });
      if (took) onTook?.();
    } finally {
      setBusy(false);
    }
  };

  const release = async (): Promise<void> => {
    setBusy(true);
    try {
      await releaseGrid(ctx);
    } finally {
      setBusy(false);
    }
  };

  return { fit, release, busy, canRelease: ownerClass(owner) === "web" };
}

export function GridControls(props: GridControlsProps) {
  const { fit, release, busy, canRelease } = useGridActions(props, useConfirm());
  const btn = "kb-term__btn";
  return (
    <>
      <button type="button" className={btn} data-testid="kb-term-fit" disabled={busy} onClick={() => void fit()}>
        Fit to window
      </button>
      {canRelease ? (
        <button
          type="button"
          className={btn}
          data-testid="kb-term-release"
          disabled={busy}
          onClick={() => void release()}
        >
          Release grid
        </button>
      ) : null}
    </>
  );
}
