// RAILBOARD — the Board tab's live badge: open asks addressed to the operator.
// Reads the same ["slate", slug] query as the tab body, so it costs no second
// fetch; `slate.updated` invalidation keeps it live. The project comes from
// `useTermProject` (the session's, or the terminal's own cwd before a capture),
// read off the session card: the badge of every tab runs while the panel is
// open, so it never asks for the session's detail bundle.

import { useSlateBoard } from "../../../hooks/useSlates";
import { useTermProject } from "../../useTermProject";
import { badgeCount } from "./boardRows";

export function useBoardBadge(): number | undefined {
  const slug = useTermProject().project ?? "";
  const { board } = useSlateBoard(slug);
  if (!slug) return undefined;
  const n = badgeCount(board);
  return n > 0 ? n : undefined;
}
