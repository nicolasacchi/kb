// Conversation view: when does Ctrl/Cmd+C mean "copy the selection" rather
// than "send ^C to the terminal"? Pure predicates; the caller computes
// `selectionInView` from the live DOM selection.

export interface CopyKeyEvent {
  type: string;
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

/**
 * "copy" only for a keydown of Ctrl+C or Cmd+C (Shift allowed, so Ctrl+Shift+C
 * works too) with a non-empty selection inside the view; null otherwise.
 */
export function convCopyAction(ev: CopyKeyEvent, selectionInView: boolean): "copy" | null {
  if (ev.type !== "keydown") return null;
  if (!selectionInView) return null;
  if (ev.altKey) return null;
  if (ev.ctrlKey === ev.metaKey) return null; // exactly one of Ctrl / Cmd
  return ev.key === "c" || ev.key === "C" ? "copy" : null;
}

/** True only for a non-collapsed selection whose BOTH ends are inside `root`. */
export function selectionInsideView<N>(
  sel: { isCollapsed: boolean; anchorNode: N | null; focusNode: N | null } | null,
  root: { contains(node: N): boolean } | null,
): boolean {
  if (!sel || !root || sel.isCollapsed) return false;
  if (!sel.anchorNode || !sel.focusNode) return false;
  return root.contains(sel.anchorNode) && root.contains(sel.focusNode);
}
