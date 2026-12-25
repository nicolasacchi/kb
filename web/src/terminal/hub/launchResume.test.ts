import { describe, expect, it } from "vitest";
import type { SessionRow } from "../../api/generated/SessionRow";
import { groupCwdsByProject, isPlainResumeToken, resumableRows, resumeFolder, resumeRefusal } from "./launchResume";

const row = (p: Partial<SessionRow>): SessionRow =>
  ({ session_id: "s1", harness: "claude", cwd: "/w/a", started_at: 10, display_name: "n", ...p }) as SessionRow;

describe("isPlainResumeToken", () => {
  it.each([
    ["abc", true],
    ["a", true],
    ["a.b_c:d-e", true],
    ["0123-abcd", true],
    ["a".repeat(128), true],
    ["a".repeat(129), false],
    ["", false],
    ["-abc", false],
    [".abc", false],
    ["_abc", false],
    ["a b", false],
    ["a/b", false],
    ["a;b", false],
    ["a\nb", false],
    ["é", false],
  ])("%j -> %s", (s, ok) => expect(isPlainResumeToken(s)).toBe(ok));
});

describe("resumableRows", () => {
  it("drops only a row whose id could never be a launch argument", () => {
    const rows = [row({ harness: "kimi", session_id: "k" }), row({ session_id: "nocwd", cwd: undefined }), row({ session_id: "-bad" })];
    expect(resumableRows(rows).map((r) => r.session_id)).toEqual(["k", "nocwd"]);
    expect(resumeRefusal(row({ session_id: "-bad" }))).toMatch(/id/);
  });
});

describe("resumeFolder", () => {
  const known = ["/w/other", null, "/w/a", "/srv/kb", "/w/kb"];
  it("is the session's own folder", () => {
    expect(resumeFolder(row({ cwd: "/w/a", project_slug: "kb" }), known)).toBe("/w/a");
  });
  it.each([
    ["the runner did not find it", { cwd: "/tmp/worktree" }, "/tmp/worktree"],
    ["it has none", { cwd: undefined }, null],
    ["it is not absolute", { cwd: "rel/dir" }, null],
  ])("when %s: the first known folder with its project's name", (_n, p, gone) => {
    expect(resumeFolder(row({ ...p, project_slug: "kb" }), known, gone)).toBe("/srv/kb");
    expect(resumeFolder(row({ ...p, project_slug: "nowhere" }), known, gone)).toBe("");
    expect(resumeFolder(row({ ...p, project_slug: undefined }), known, gone)).toBe("");
  });
});

describe("groupCwdsByProject", () => {
  it("keeps the most recent cwd per project, newest group first, dropping invalid cwds", () => {
    const out = groupCwdsByProject([
      row({ project_key: "p1", cwd: "/old", started_at: 1 }),
      row({ project_key: "p1", cwd: "/new", started_at: 5 }),
      row({ project_key: "p2", cwd: "/two", started_at: 9 }),
      row({ project_key: "p3", cwd: "nope", started_at: 99 }),
      row({ project_key: undefined, folder: "f", cwd: "/f", started_at: 3 }),
    ]);
    expect(out).toEqual([
      { group: "p2", cwd: "/two" },
      { group: "p1", cwd: "/new" },
      { group: "f", cwd: "/f" },
    ]);
  });
});
