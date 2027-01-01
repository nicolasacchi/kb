// The files the agent's own tools changed in the turns of a conversation. Pure: no React, no request.

import type { Turn } from "../../api/generated/Turn";

/** A capture's time is that of the session's last entry; the report that the turn ended comes a moment after it. */
export const CAPTURE_SLACK_SECS = 5;

const EDIT_TOOLS: ReadonlySet<string> = new Set(["edit", "multiedit", "write", "notebookedit"]);

export interface ToolFile {
  /** As the agent named it. */
  readonly path: string;
  /** Written whole (`write`), not changed in places. */
  readonly made: boolean;
  /** The turn that did it. */
  readonly turn: Turn;
}

/** Every file a tool edited or wrote, in order. A call that failed changed nothing. */
export function toolFiles(turns: readonly Turn[]): ToolFile[] {
  const out: ToolFile[] = [];
  for (const turn of turns) {
    for (const it of turn.items) {
      if (it.item !== "ToolCall" || it.result?.is_error === true) continue;
      const tool = it.name.toLowerCase();
      const diff = it.view?.view === "diff" ? it.view : null;
      const path = diff !== null ? (diff.path ?? it.path_for_link) : EDIT_TOOLS.has(tool) ? it.path_for_link : null;
      if (path) out.push({ path, made: tool === "write", turn });
    }
  }
  return out;
}

/** The files the agent itself edited or wrote in these turns, each once, in order. */
export const changedFiles = (turns: readonly Turn[]): string[] => [...new Set(toolFiles(turns).map((f) => f.path))];
