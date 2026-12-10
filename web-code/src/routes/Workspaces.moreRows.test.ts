import { describe, expect, it, vi } from "vitest";
import type { SetSummary } from "../api/types";
import { workspaceMoreRows } from "./Workspaces";

// PH2-CSHELL - the phone row's More sheet: Rename, Duplicate and Delete, each
// carrying the `data-kbc-workspace-*` hook the desktop button carries, Delete
// the warn row. The sheet closes on select (`MoreSheet`), so the handlers run
// exactly once per tap.
const w = { id: "set_1", name: "alpha" } as SetSummary;

describe("workspaceMoreRows", () => {
  const handlers = () => ({
    startRename: vi.fn(),
    duplicateWorkspace: vi.fn(),
    removeWorkspace: vi.fn(),
  });

  it("is Rename, Duplicate, Delete in that order, each with its e2e hook", () => {
    const rows = workspaceMoreRows(w, handlers());
    expect(rows.map((r) => ("label" in r ? r.label : ""))).toEqual(["Rename", "Duplicate", "Delete"]);
    expect(rows.map((r) => ("attrs" in r ? r.attrs : undefined))).toEqual([
      { "data-kbc-workspace-rename": "set_1" },
      { "data-kbc-workspace-duplicate": "set_1" },
      { "data-kbc-workspace-delete": "set_1" },
    ]);
  });

  it("only Delete is destructive", () => {
    const rows = workspaceMoreRows(w, handlers());
    expect(rows.map((r) => ("danger" in r ? !!r.danger : false))).toEqual([false, false, true]);
  });

  it("each row runs its own handler with the workspace", () => {
    const h = handlers();
    const rows = workspaceMoreRows(w, h);
    for (const r of rows) (r as { onSelect: () => void }).onSelect();
    expect(h.startRename).toHaveBeenCalledWith(w);
    expect(h.duplicateWorkspace).toHaveBeenCalledWith(w);
    expect(h.removeWorkspace).toHaveBeenCalledWith(w);
  });
});
