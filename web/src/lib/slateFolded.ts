import type { SlateBoardResponse } from "../api/slateTypes";

/// What the board folded for its age, in words: "7 older status lines, 1 older
/// ask". Empty when nothing is folded.
export function foldedText(
  board: Pick<SlateBoardResponse, "folded_found_idea" | "folded_now" | "folded_ask" | "folded_hand">,
): string {
  const parts: [number | undefined, string][] = [
    [board.folded_now, "status line"],
    [board.folded_hand, "hand"],
    [board.folded_ask, "ask"],
    [board.folded_found_idea, "found post"],
  ];
  return parts
    .filter(([n]) => (n ?? 0) > 0)
    .map(([n, what]) => `${n} older ${what}${n === 1 ? "" : "s"}`)
    .join(", ");
}
