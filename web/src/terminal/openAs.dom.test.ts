// @vitest-environment jsdom
// How a terminal opens: the setting, one terminal against it, and what always opens as a terminal.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { offerFind, takeFind } from "./findOffer";
import { mkTerm } from "./hub/switchTestKit";
import { OPEN_AS_KEY, chooseView, getOpenAs, noteTerms, opensAsConversation, resetOpenAsForTest, setOpenAs, viewOf } from "./openAs";

const OMP = mkTerm("a", { harness: "omp" });

beforeEach(() => {
  localStorage.clear();
  resetOpenAsForTest();
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe("Open agents as", () => {
  it("is Terminal unless Conversation is stored, and only the other one is kept", () => {
    expect(getOpenAs()).toBe("terminal");
    localStorage.setItem(OPEN_AS_KEY, "something else");
    expect(getOpenAs()).toBe("terminal");
    setOpenAs("conversation");
    expect(localStorage.getItem(OPEN_AS_KEY)).toBe("conversation");
    setOpenAs("terminal");
    expect(localStorage.getItem(OPEN_AS_KEY)).toBeNull();
  });

  it("a storage that refuses costs only the memory of it", () => {
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new Error("blocked");
    });
    setOpenAs("conversation");
    expect(getOpenAs()).toBe("conversation");
  });

  it("one terminal is opened the other way until the setting is changed", () => {
    chooseView("a", "conversation");
    expect(viewOf("a", OMP)).toBe("conversation");
    expect(viewOf("b", mkTerm("b", { harness: "omp" }))).toBe("terminal");
    setOpenAs("conversation");
    chooseView("a", "terminal");
    expect(viewOf("a", OMP)).toBe("terminal");
    setOpenAs("conversation");
    expect(viewOf("a", OMP)).toBe("conversation");
  });

  it("a hit of the search opens the terminal, whose history it is in", () => {
    setOpenAs("conversation");
    offerFind("a", "needle");
    expect(viewOf("a", OMP)).toBe("terminal");
    // Asking does not take it from the terminal's Find.
    expect(takeFind("a")).toBe("needle");
    expect(viewOf("a", OMP)).toBe("conversation");
  });

  it("by id it answers from the list; one that is not listed opens as a terminal", () => {
    setOpenAs("conversation");
    expect(opensAsConversation("a")).toBe(false);
    noteTerms([OMP, mkTerm("b", { harness: "omp", session_id: null })]);
    expect(opensAsConversation("a")).toBe(true);
    expect(opensAsConversation("b")).toBe(false);
  });
});
