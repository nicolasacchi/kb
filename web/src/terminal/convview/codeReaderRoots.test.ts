import { describe, expect, it } from "vitest";
import { MISS_COMMIT_NO_ROOT, buildCodeReader } from "./codeReaderRoots";

const CODE = "https://code.example";
const build = (codeRepos: Record<string, string>, commits: Parameters<typeof buildCodeReader>[0]["commits"] = []) =>
  buildCodeReader({ codeUrl: CODE, codeRepos, commits })!;

describe("repoFor", () => {
  const r = build({ "/a/kb": "kb", "/a/kb/web": "kb-web", "/a/kb-research": "research" });

  it("a hit returns the repo and the repo-relative path", () => {
    expect(r.repoFor("/a/kb/src/lib.rs")).toEqual({ repo: "kb", rel: "src/lib.rs" });
  });

  it("the longest matching root wins", () => {
    expect(r.repoFor("/a/kb/web/x.ts")).toEqual({ repo: "kb-web", rel: "x.ts" });
    expect(r.repoFor("/a/kb/webby/x.ts")).toEqual({ repo: "kb", rel: "webby/x.ts" });
  });

  it("matches on a path-component boundary: /a/kb never claims /a/kb-research", () => {
    expect(build({ "/a/kb": "kb" }).repoFor("/a/kb-research/x.md")).toBeNull();
    expect(r.repoFor("/a/kb-research/x.md")).toEqual({ repo: "research", rel: "x.md" });
  });

  it("misses: relative, dot segments, empty segments, outside, the root itself, worktrees", () => {
    for (const p of ["src/lib.rs", "./a/kb/x", "/a/kb/../x.rs", "/a/kb/./x.rs", "/a/kb//x.rs", "/a/kb/", "/a/kb", "/b/x.rs", "", "/"]) {
      expect(r.repoFor(p), p).toBeNull();
    }
    // A worktree root misses unless it is declared itself.
    expect(r.repoFor("/a/kb-wt/feature/x.rs")).toBeNull();
    expect(build({ "/a/kb": "kb", "/a/kb-wt/feature": "kb" }).repoFor("/a/kb-wt/feature/x.rs")).toEqual({ repo: "kb", rel: "x.rs" });
  });

  it("a miss carries a reason", () => {
    expect(r.missReason!("src/x")).toContain("not absolute");
    expect(r.missReason!("/a/kb/../x")).toContain("segment");
    expect(r.missReason!("/zzz/x")).toContain("code_repos");
  });

  it("unusable declared roots are ignored; an empty table builds no reader", () => {
    expect(buildCodeReader({ codeUrl: CODE, codeRepos: {} })).toBeUndefined();
    expect(buildCodeReader({ codeUrl: CODE, codeRepos: undefined })).toBeUndefined();
    expect(buildCodeReader({ codeUrl: CODE, codeRepos: { "/": "x", "rel": "x", "/a/": "x", "/a/../b": "x", "/ok": "" } })).toBeUndefined();
  });
});

describe("commitRepo", () => {
  const FULL = "abcdef1234567890abcdef1234567890abcdef12";
  it("maps the commit's repo_root by exact key, ignoring a trailing slash and case of the sha", () => {
    const r = build({ "/work/example": "example" }, [{ sha: FULL.slice(0, 7), sha_full: FULL, repo_root: "/work/example/" }]);
    expect(r.commitRepo!(FULL)).toBe("example");
    expect(r.commitRepo!(FULL.toUpperCase())).toBe("example");
  });

  it("is an exact match: a root under a declared one, an undeclared root, no root, or an unknown sha miss", () => {
    const r = build({ "/work/example": "example" }, [
      { sha_full: FULL, repo_root: "/work/example/sub" },
      { sha_full: "1".repeat(40), repo_root: "/elsewhere" },
      { sha_full: "2".repeat(40) },
    ]);
    expect(r.commitRepo!(FULL)).toBeNull();
    expect(r.commitRepo!("1".repeat(40))).toBeNull();
    expect(r.commitRepo!("2".repeat(40))).toBeNull();
    expect(r.commitRepo!("3".repeat(40))).toBeNull();
  });

  it("an empty sha_full falls back to the abbreviated sha", () => {
    const r = build({ "/work/example": "example" }, [{ sha: FULL, sha_full: "", repo_root: "/work/example" }]);
    expect(r.commitRepo!(FULL)).toBe("example");
  });

  it("a commit row with no repo_root gets its own miss reason; an undeclared root has none", () => {
    const r = build({ "/work/example": "example" }, [
      { sha_full: "2".repeat(40) },
      { sha_full: "1".repeat(40), repo_root: "/elsewhere" },
      { sha_full: FULL, repo_root: "/work/example" },
    ]);
    expect(r.commitMissReason!("2".repeat(40))).toBe(MISS_COMMIT_NO_ROOT);
    expect(r.commitMissReason!("1".repeat(40))).toBeUndefined();
    expect(r.commitMissReason!(FULL)).toBeUndefined();
    expect(r.commitMissReason!("3".repeat(40))).toBeUndefined();
  });
});
