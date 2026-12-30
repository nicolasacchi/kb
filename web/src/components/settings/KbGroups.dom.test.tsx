// @vitest-environment jsdom
// Settings show every corpus, under what it holds. Nothing is hidden there.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import type { CorpusRow } from "../../lib/corpora";

const KBS: CorpusRow[] = [
  { name: "memory", kind: "memory", memory_scope: "global" },
  { name: "notes", kind: "documents" },
  { name: "sessions", kind: "sessions" },
  { name: "uploads", kind: "files" },
];
vi.mock("../../api/client", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/client")>()),
  fetchKbs: vi.fn(async () => KBS),
}));

import { fetchKbs } from "../../api/client";
import Admin from "./Admin";
import KbGroups from "./KbGroups";

afterEach(cleanup);

describe("KbGroups", () => {
  const text = (rows: CorpusRow[]) => {
    const { container } = render(<KbGroups rows={rows}>{(k) => <p key={k.name}>{k.name}</p>}</KbGroups>);
    return Array.from(container.querySelectorAll("h4, p")).map((e) => e.textContent);
  };

  it("draws every corpus under its heading", () => {
    expect(text(KBS)).toEqual(["Documents", "notes", "Files", "uploads", "Memories", "memory", "Sessions", "sessions"]);
  });

  it("has no heading when there is one group", () => {
    expect(text(KBS.slice(1, 2))).toEqual(["notes"]);
  });
});

describe("the Admin table", () => {
  it("keeps every corpus and its two actions, with a heading row per group", async () => {
    render(<Admin />);
    expect((await screen.findByText("Memories")).tagName).toBe("TH");
    expect(Array.from(document.querySelectorAll("tbody code")).map((e) => e.textContent)).toEqual([
      "notes",
      "uploads",
      "memory",
      "sessions",
    ]);
    expect(screen.getAllByRole("button", { name: /drop kb/ })).toHaveLength(4);
    expect(screen.getAllByRole("button", { name: /purge history/ })).toHaveLength(4);
  });

  it("has no heading row when every corpus holds documents", async () => {
    vi.mocked(fetchKbs).mockResolvedValueOnce([KBS[1]] as never);
    render(<Admin />);
    expect(await screen.findByText("notes")).toBeTruthy();
    expect(screen.queryByText("Documents")).toBeNull();
  });
});
