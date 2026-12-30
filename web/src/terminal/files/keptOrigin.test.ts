// FILESTAB - where a kept file came from.
import { describe, expect, it } from "vitest";
import type { TermRow } from "../../api/terms";
import { keptOrigin, type Here } from "./keptOrigin";

const terms = [
  { id: "t1", harness: "claude", cwd: "/w/alpha" },
  { id: "t2", harness: "omp", cwd: "/w/beta" },
] as unknown as TermRow[];
const here: Here = { termId: "t1", sid: "s1", terms };

describe("keptOrigin", () => {
  it.each([
    ["this session, whatever the terminal", { term_id: "t2", session_id: "s1" }, { from: "This session", session: null }],
    ["this terminal, of an earlier session", { term_id: "t1", session_id: "s0" }, { from: "This terminal", session: "s0" }],
    ["the share sheet", { term_id: "share" }, { from: "Shared from the phone", session: null }],
    ["a terminal in the list, by its name", { term_id: "t2", session_id: "s2" }, { from: "omp · beta (t2)", session: "s2" }],
    ["one that is gone", { term_id: "t9", session_id: "s9" }, { from: "An ended terminal", session: "s9" }],
    ["none said", { term_id: null }, { from: "An ended terminal", session: null }],
  ])("%s", (_what, file, want) => {
    expect(keptOrigin(file, here)).toEqual(want);
  });

  it("a session that is only guessed is never said to be this one, but can be opened", () => {
    expect(keptOrigin({ term_id: "t1", session_id: "s1" }, { ...here, presumed: true })).toEqual({ from: "This terminal", session: "s1" });
  });

  it("without the session of the file, or of this terminal, the terminal says it", () => {
    expect(keptOrigin({ term_id: "t1" }, here)).toEqual({ from: "This terminal", session: null });
    expect(keptOrigin({ term_id: "t1", session_id: "" }, { ...here, sid: "" })).toEqual({ from: "This terminal", session: null });
    expect(keptOrigin({ term_id: "t1" }, { ...here, sid: undefined })).toEqual({ from: "This terminal", session: null });
  });

  it("while the terminals are not known, none is called ended", () => {
    expect(keptOrigin({ term_id: "t2" }, { ...here, terms: null }).from).toBe("Another terminal");
  });
});
