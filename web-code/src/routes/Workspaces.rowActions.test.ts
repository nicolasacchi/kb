import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { SetSummary } from "../api/types";
import { WorkspaceRowActions } from "./Workspaces";

// DK-CODE-A - the desktop row's Rename, Duplicate and Delete are icon buttons.
// Each keeps the word as its accessible name AND tooltip, and the e2e hook.
const w = { id: "set_1", name: "alpha" } as SetSummary;
const noop = () => undefined;

function html(duplicating = false): string {
  return renderToStaticMarkup(
    createElement(WorkspaceRowActions, {
      w,
      duplicating,
      onRename: noop,
      onDuplicate: noop,
      onDelete: noop,
    }),
  );
}

describe("WorkspaceRowActions", () => {
  it("renders three icon buttons, each named and titled, with its data hook", () => {
    const out = html();
    const buttons = [...out.matchAll(/<button\b[^>]*>/g)].map((m) => m[0]);
    expect(buttons).toHaveLength(3);
    for (const [label, hook] of [
      ["Rename", "data-kbc-workspace-rename"],
      ["Duplicate", "data-kbc-workspace-duplicate"],
      ["Delete", "data-kbc-workspace-delete"],
    ] as const) {
      const tag = buttons.find((b) => b.includes(`${hook}="set_1"`));
      expect(tag, hook).toBeTruthy();
      expect(tag).toContain(`aria-label="${label}"`);
      expect(tag).toContain(`title="${label}"`);
    }
    // an icon, not a word: no visible text node inside any button
    expect(out.replace(/<svg[\s\S]*?<\/svg>/g, "").replace(/<[^>]+>/g, "")).toBe("");
  });

  it("Delete is the warn tone and the row is in Rename, Duplicate, Delete order", () => {
    const out = html();
    expect(out.indexOf("workspace-rename")).toBeLessThan(out.indexOf("workspace-duplicate"));
    expect(out.indexOf("workspace-duplicate")).toBeLessThan(out.indexOf("workspace-delete"));
    const del = [...out.matchAll(/<button\b[^>]*>/g)].map((m) => m[0]).find((b) => b.includes("workspace-delete"));
    expect(del).toContain("kb-ibtn--warn");
  });

  it("Duplicate is disabled and says so while it runs", () => {
    const out = html(true);
    const dup = [...out.matchAll(/<button\b[^>]*>/g)].map((m) => m[0]).find((b) => b.includes("workspace-duplicate"));
    expect(dup).toContain("disabled");
    expect(dup).toContain('aria-label="Duplicating…"');
  });
});
