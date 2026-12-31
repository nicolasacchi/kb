import { describe, expect, it } from "vitest";
import {
  MISS_COMMITTED_UNKNOWN,
  MISS_COMMIT_NO_ROOT,
  MISS_NOT_COMMITTED,
  MISS_NO_BRANCH,
  MISS_NO_ROOT,
  buildCodeReader,
  declaredRepo,
  type CopyRoot,
} from "./codeReaderRoots";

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

  it("misses: relative, dot segments, empty segments, outside, the root itself, unknown copies", () => {
    for (const p of ["src/lib.rs", "./a/kb/x", "/a/kb/../x.rs", "/a/kb/./x.rs", "/a/kb//x.rs", "/a/kb/", "/a/kb", "/b/x.rs", "", "/"]) {
      expect(r.repoFor(p), p).toBeNull();
    }
    // A copy nobody told of misses unless it is declared itself.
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

describe("a copy of a declared main folder", () => {
  const FULL = "abcdef1234567890abcdef1234567890abcdef12";
  const copy = (over: Partial<CopyRoot> = {}): CopyRoot => ({ folder: "/w/copies/login", main: "/a/kb", branch: "fix/login", uncommitted: [], ...over });
  const of = (copies: CopyRoot[], codeRepos: Record<string, string> = { "/a/kb": "kb" }) =>
    buildCodeReader({ codeUrl: CODE, codeRepos, copies, commits: [{ sha_full: FULL, repo_root: "/w/copies/login" }] })!;

  it("a committed file opens as its branch has it, under the main folder's name", () => {
    expect(of([copy()]).repoFor("/w/copies/login/src/a.rs")).toEqual({ repo: "kb", rel: "src/a.rs", ref: "fix/login" });
    expect(of([copy()]).repoFor("/w/copies/login-2/src/a.rs")).toBeNull();
    // The main folder's own files are read as they are on disk.
    expect(of([copy()]).repoFor("/a/kb/src/a.rs")).toEqual({ repo: "kb", rel: "src/a.rs" });
  });

  it.each<[string, Partial<CopyRoot>, string]>([
    ["the file is not committed", { uncommitted: ["src/a.rs"] }, MISS_NOT_COMMITTED],
    ["its folder is new", { uncommitted: ["src/"] }, MISS_NOT_COMMITTED],
    ["it is not known", { uncommitted: undefined }, MISS_COMMITTED_UNKNOWN],
    ["the copy is on no branch", { branch: null }, MISS_NO_BRANCH],
    ["the main folder is not declared", { main: "/b/other" }, MISS_NO_ROOT],
  ])("no link when %s, and the reason is said", (_, over, why) => {
    const r = of([copy(over)]);
    expect(r.repoFor("/w/copies/login/src/a.rs")).toBeNull();
    expect(r.missReason!("/w/copies/login/src/a.rs")).toBe(why);
  });

  it("a copy inside the main folder is not taken for a folder of it", () => {
    const inside = copy({ folder: "/a/kb/.worktrees/login" });
    expect(of([inside]).repoFor("/a/kb/.worktrees/login/src/a.rs")).toEqual({ repo: "kb", rel: "src/a.rs", ref: "fix/login" });
  });

  it("a copy that is declared itself keeps its own entry", () => {
    expect(of([copy()], { "/a/kb": "kb", "/w/copies/login": "own" }).repoFor("/w/copies/login/a.rs")).toEqual({ repo: "own", rel: "a.rs" });
  });

  it("a commit made in a copy is one of the repository, on a branch or not", () => {
    expect(of([copy({ branch: null, uncommitted: undefined })]).commitRepo!(FULL)).toBe("kb");
    expect(of([]).commitRepo!(FULL)).toBeNull();
    expect(of([copy({ main: "/b/other" })]).commitRepo!(FULL)).toBeNull();
  });
});

describe("declaredRepo", () => {
  const kb = (code_repos?: Record<string, string>, code_url: string | null = CODE) => ({ code_url, code_repos });
  it("takes the first folder that is declared, and never a folder below or above one", () => {
    const kbs = [kb(), kb({ "/a/kb": "kb", "/w/login": "login" })];
    expect(declaredRepo(kbs, ["/w/x", "/a/kb"])).toEqual({ codeUrl: CODE, repo: "kb" });
    expect(declaredRepo(kbs, ["/w/login", "/a/kb"])?.repo).toBe("login");
    for (const folder of ["/a", "/a/kb/sub", "/a/kb-2", undefined]) expect(declaredRepo(kbs, [folder])).toBeNull();
    expect(declaredRepo(undefined, ["/a/kb"])).toBeNull();
  });

  it("needs an address, and two corpora must say the same", () => {
    expect(declaredRepo([kb({ "/a/kb": "kb" }, null)], ["/a/kb"])).toBeNull();
    expect(declaredRepo([kb({ "/a/kb": "kb" }, "javascript:alert(1)")], ["/a/kb"])).toBeNull();
    expect(declaredRepo([kb({ "/a/kb": "kb" }), kb({ "/a/kb": "kb" }, `${CODE}/`)], ["/a/kb"])).toEqual({ codeUrl: CODE, repo: "kb" });
    expect(declaredRepo([kb({ "/a/kb": "kb" }), kb({ "/a/kb": "other" })], ["/a/kb"])).toBeNull();
  });
});
