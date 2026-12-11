import { useEffect } from "react";

/// DK-CODEREV-B — the value of `--rdiff-drafts-h` for a tray measured at `h`
/// CSS px: whole pixels, rounded UP so the last hunk never ends under the tray's
/// top edge. `null` (no tray mounted, no measurement yet) and any
/// non-positive or non-finite height are "0px". The stylesheet adds the tray's
/// own offset from the viewport edge.
export function draftsPadding(h: number | null): string {
  if (h === null || !Number.isFinite(h) || h <= 0) return "0px";
  return `${Math.ceil(h)}px`;
}

/// Publish the mounted drafts tray's height as `--rdiff-drafts-h` on the review
/// root, so the diff body reserves exactly the room the tray takes instead of
/// its 60vh maximum. Observes the tray (`[data-kbc-rdiff-drafts]`, mounted only
/// while open) with a ResizeObserver and clears the property on close and on
/// unmount. With no ResizeObserver it measures once.
export function useDraftsHeight(open: boolean, enabled = true): void {
  useEffect(() => {
    if (!open || !enabled) return;
    const tray = document.querySelector<HTMLElement>("[data-kbc-rdiff-drafts]");
    const root = tray?.closest<HTMLElement>("[data-kbc-rdiff]");
    if (!tray || !root) return;
    const measure = () => root.style.setProperty("--rdiff-drafts-h", draftsPadding(tray.getBoundingClientRect().height));
    measure();
    if (typeof ResizeObserver === "undefined") {
      return () => root.style.removeProperty("--rdiff-drafts-h");
    }
    const ro = new ResizeObserver(measure);
    ro.observe(tray);
    return () => {
      ro.disconnect();
      root.style.removeProperty("--rdiff-drafts-h");
    };
  }, [open, enabled]);
}
