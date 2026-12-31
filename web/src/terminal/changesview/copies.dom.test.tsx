// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import type { TermChangesPlace } from "../../api/generated/TermChangesPlace";
import type { TermCopy } from "../../api/generated/TermCopy";
import { copyFacts, elsewhereWords, nothingHere, ownName, parseCopies, placeLine, placeWords } from "./copies";
import { COPIES_SHOWN, CopyChoice } from "./CopyChoice";

const NOW = 1_700_000_000;
const copy = (n: number, over: Partial<TermCopy> = {}): TermCopy => ({
  id: String(n).padStart(16, "0"),
  name: `copy-${n}`,
  folder: `/w/copy-${n}`,
  main: false,
  own: false,
  branch: `fix/${n}`,
  committed_at: NOW - n * 3600,
  ...over,
});
const main = copy(0, { name: "garden", main: true, own: true, branch: "main" });
const place = (over: Partial<TermChangesPlace> = {}): TermChangesPlace => ({ folder: "/w/x", name: "x", main: false, branch: "fix/1", commits: 0, default_branch: false, ...over });
const answer = (over: Partial<TermChangesAnswer> = {}): TermChangesAnswer => ({ state: "listed", base_label: null, files: [], more: 0, unnamed: 0, truncated: false, place: place(), ...over });
const file = (count?: number): TermChangesAnswer["files"][number] => ({ path: "a", status: "untracked", added: null, removed: null, binary: false, stamp: "1", ...(count === undefined ? {} : { count }) });

afterEach(cleanup);

describe("the line of a place", () => {
  it.each<[string, Partial<TermChangesAnswer>, string]>([
    ["all in one", { files: [file(), file()], place: place({ commits: 3 }) }, "Branch fix/1: 3 commits, 2 files not committed."],
    ["one of each", { files: [file()], place: place({ commits: 1 }) }, "Branch fix/1: 1 commit, 1 file not committed."],
    ["nothing", {}, "Branch fix/1: no commits of its own, everything is committed."],
    ["a number that is not known", { place: place({ commits: null }) }, "Branch fix/1: number of commits not known, everything is committed."],
    ["the default branch", { place: place({ main: true, branch: "main", commits: null, default_branch: true }) }, "Branch main: everything is committed."],
    ["work on the default branch that the remote does not have", { place: place({ main: true, branch: "main", commits: 2, default_branch: true }) }, "Branch main: 2 commits not in the remote main, everything is committed."],
    ["no branch", { place: place({ branch: null, commits: 2 }) }, "On no branch: 2 commits, everything is committed."],
    ["a folder with many files, and files that are not named", { files: [file(120)], unnamed: 1 }, "Branch fix/1: no commits of its own, 121 files not committed."],
    ["more than was read", { files: [file()], more: 4, truncated: true }, "Branch fix/1: no commits of its own, at least 5 files not committed."],
  ])("%s", (_, over, want) => expect(placeLine(answer(over))).toBe(want));

  it("says when only a folder below was looked at", () => {
    expect(placeLine(answer(), "web/app")).toBe("Branch fix/1: no commits of its own, everything in web/app is committed.");
    expect(ownName({ state: "listed", copies: [main], more: 0, sub: "web/app" })).toBe("main folder, web/app");
  });

  it("nothing was done only when that is sure", () => {
    expect(nothingHere(answer())).toBe(true);
    for (const over of [{ files: [file()] }, { unnamed: 1 }, { truncated: true }, { place: undefined }, { place: place({ commits: null }) }, { place: place({ commits: 1 }) }, { place: place({ commits: 2, default_branch: true }) }, { place: place({ commits: null, default_branch: true }) }]) {
      expect(nothingHere(answer(over))).toBe(false);
    }
  });

  it("commits on the main branch are never called no changes", () => {
    const all = { state: "listed" as const, copies: [main, copy(1)], more: 0 };
    const at = (commits: number | null): string => placeWords(answer({ place: place({ main: true, branch: "main", default_branch: true, commits }) }), all, null);
    expect(at(0)).toBe("No changes here. The work may be in a copy.");
    expect(at(1)).toBe("Branch main: 1 commit not in the remote main, everything is committed.");
    // Without a remote nobody can say whether the session's work is among them.
    expect(at(null)).toBe("Branch main: everything is committed. The work may be in a copy.");
  });
});

describe("the copies", () => {
  it("are told apart by branch and last commit, and a time that is not known is not made up", () => {
    expect(copyFacts(copy(3), NOW * 1000)).toBe("branch fix/3, last commit 3h ago");
    expect(copyFacts(copy(3, { branch: "copy-3", own: true, committed_at: null }), NOW * 1000)).toBe("started here");
    expect(copyFacts(copy(3, { branch: null }), NOW * 1000)).toBe("on no branch, last commit 3h ago");
  });

  it("an answer that is not understood is an error, never an empty list", () => {
    expect(() => parseCopies({ state: "later", copies: [] })).toThrow();
    expect(() => parseCopies({ state: "listed" })).toThrow();
    expect(parseCopies({ state: "runner-too-old", copies: [], more: 0 }).copies).toEqual([]);
  });

  it("where else to look depends on where one is", () => {
    const all = { state: "listed" as const, copies: [main, copy(1)], more: 0 };
    expect(elsewhereWords(all, null)).toBe("The work may be in a copy.");
    expect(elsewhereWords(all, copy(1).id)).toBe("The work may be in the main folder.");
    expect(elsewhereWords({ ...all, copies: [...all.copies, copy(2)] }, copy(1).id)).toBe("The work may be in another copy.");
    expect(elsewhereWords({ ...all, copies: [main] }, null)).toBeNull();
  });
});

describe("the choice", () => {
  const many = { state: "listed" as const, copies: [main, ...Array.from({ length: 8 }, (_, i) => copy(i + 1))], more: 0 };
  const names = (): (string | undefined)[] => screen.getAllByTestId("copy-choice-item").map((b) => b.firstElementChild?.textContent ?? undefined);

  it("offers the main folder and the copies with the newest commits, and all when asked", () => {
    const onChoose = vi.fn<(c: TermCopy) => void>();
    render(<CopyChoice copies={many} copy={null} onChoose={onChoose} />);
    expect(screen.queryByTestId("copy-choice-item")).toBeNull();
    fireEvent.click(screen.getByTestId("copy-choice-open"));
    expect(names()).toEqual(["main folder", ...Array.from({ length: COPIES_SHOWN }, (_, i) => `copy-${i + 1}`)]);
    fireEvent.click(screen.getByTestId("copy-choice-all"));
    expect(names()).toHaveLength(9);
    fireEvent.click(screen.getAllByTestId("copy-choice-item")[8]);
    expect(onChoose.mock.calls.map(([c]) => c.name)).toEqual(["copy-8"]);
    expect(screen.queryByTestId("copy-choice-item")).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId("copy-choice-open"));
  });

  it("the shown one is always among them, and Escape closes only the choice", () => {
    const behind = vi.fn();
    window.addEventListener("keydown", behind);
    render(<CopyChoice copies={many} copy={copy(8).id} onChoose={() => undefined} />);
    expect(screen.getByTestId("copy-choice-open").textContent).toBe("Changes in: copy-8");
    fireEvent.click(screen.getByTestId("copy-choice-open"));
    expect(names()).toContain("copy-8");
    fireEvent.keyDown(screen.getAllByTestId("copy-choice-item")[0], { key: "Escape" });
    window.removeEventListener("keydown", behind);
    expect(screen.queryByTestId("copy-choice-item")).toBeNull();
    expect(behind).not.toHaveBeenCalled();
  });
});
