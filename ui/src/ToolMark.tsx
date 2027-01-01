// The mark of an agent's tool, for a row that is too narrow for its word. Two tools have one; for any other the word
// stays (`hasToolMark`). It repeats a word that is there for a screen reader, so it is hidden from one.

import type { ReactElement } from "react";

const PATHS: Readonly<Record<string, string>> = {
  claude: "M8 2v12M2 8h12M3.8 3.8l8.4 8.4M12.2 3.8l-8.4 8.4",
  omp: "M3 4.5h10M6 4.5v8M10.5 4.5V11q0 1.5 1.5 1.5",
};

export const hasToolMark = (tool: string): boolean => Object.hasOwn(PATHS, tool);

export function ToolMark({ tool, size = 16 }: { tool: string; size?: number }): ReactElement | null {
  if (!hasToolMark(tool)) return null;
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.5"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      data-tool={tool}
    >
      <path d={PATHS[tool]} />
    </svg>
  );
}
