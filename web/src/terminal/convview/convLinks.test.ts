import { describe, expect, it } from "vitest";
import type { SessionFileOut } from "../../api/generated/SessionFileOut";
import { commitHref } from "../../api/sessionCard";
import { codeReaderUrl } from "../../lib/codeLensUrl";
import { MISS_COMMIT_NO_ROOT, buildCodeReader } from "./codeReaderRoots";
import { EMPTY_CTX, MISS_NO_COMMIT_REPO, NO_CODE_READER, linkPath, linkify, resolveDispatch, resolveSessionId, type LinkCtx, type Segment } from "./convLinks";

function file(path: string, over: Partial<SessionFileOut> = {}): SessionFileOut {
  return {
    path,
    basename: path.split("/").pop()!,
    action: "read",
    in_corpus: false,
    via_subagent: false,
    ...over,
  };
}

function ctxOf(files: SessionFileOut[], commits: [string, string?][] = []): LinkCtx {
  return {
    files: new Map(files.map((f) => [f.path, f])),
    commits: new Set(commits.map(([s]) => s)),
    commitSubjects: new Map(commits.filter(([, subj]) => subj).map(([s, subj]) => [s, subj!])),
  };
}

const commitsCtx = (commits: [string, string?][]): LinkCtx => ctxOf([], commits);

const join = (s: Segment[]) => s.map((x) => x.text).join("");
const kinds = (s: Segment[]) => s.map((x) => x.t);

const SHA40 = "0123456789abcdef0123456789abcdef01234567";

describe("urls", () => {
  it("trims trailing . ) , and leaves the punctuation in the next text segment", () => {
    for (const [tail, url] of [
      [".", "https://example.com/a"],
      [",", "https://example.com/a"],
      [")", "https://example.com/a"],
    ] as const) {
      const segs = linkify(`see ${url}${tail} ok`, EMPTY_CTX);
      expect(segs).toEqual([
        { t: "text", text: "see " },
        { t: "url", text: url, href: url },
        { t: "text", text: `${tail} ok` },
      ]);
    }
  });
  it("keeps a balanced bracket inside the url", () => {
    const segs = linkify("(https://e.com/a_(b))", EMPTY_CTX);
    expect(segs[1]).toEqual({ t: "url", text: "https://e.com/a_(b)", href: "https://e.com/a_(b)" });
  });
  it("javascript: and ftp: never become an href", () => {
    for (const s of ["javascript:alert(1)", "ftp://example.com/x", "data:text/html,hi"]) {
      const segs = linkify(s, EMPTY_CTX);
      expect(segs).toEqual([{ t: "text", text: s }]);
      expect(segs.some((x) => x.href)).toBe(false);
    }
  });
  it("a url containing a known path is one url segment", () => {
    const ctx = ctxOf([file("/r/src/a.ts")]);
    const segs = linkify("https://x.com/r/src/a.ts?q=1", ctx);
    expect(segs).toHaveLength(1);
    expect(segs[0]!.t).toBe("url");
  });
  it("an empty ctx links only urls", () => {
    const segs = linkify("src/a.ts abcdef1 https://e.com", EMPTY_CTX);
    expect(kinds(segs)).toEqual(["text", "url"]);
  });
});

describe("known files", () => {
  const ctx = ctxOf([file("/r/src/a.ts")]);
  it("matches the exact path and a boundary suffix", () => {
    expect(kinds(linkify("/r/src/a.ts", ctx))).toEqual(["file"]);
    expect(kinds(linkify("open src/a.ts now", ctx))).toEqual(["text", "file", "text"]);
    expect(kinds(linkify("a.ts", ctx))).toEqual(["file"]);
  });
  it("keeps :line and :a-b inside the segment text", () => {
    const a = linkify("at src/a.ts:12-30 here", ctx);
    expect(a[1]).toEqual({ t: "file", text: "src/a.ts:12-30", hint: "/r/src/a.ts" });
    const b = linkify("src/a.ts:12.", ctx);
    expect(b.map((x) => x.text)).toEqual(["src/a.ts:12", "."]);
  });
  it("a trailing period is not part of the path", () => {
    const segs = linkify("see src/a.ts.", ctx);
    expect(segs.map((x) => x.text)).toEqual(["see ", "src/a.ts", "."]);
  });
  it("a suffix must start on a segment boundary", () => {
    expect(kinds(linkify("rc/a.ts", ctx))).toEqual(["text"]);
    expect(kinds(linkify("xsrc/a.ts", ctx))).toEqual(["text"]);
    expect(kinds(linkify("src/a.tsx", ctx))).toEqual(["text"]);
    expect(kinds(linkify("data.ts", ctxOf([file("/r/a.ts")])))).toEqual(["text"]);
  });
  it("a path inside a longer word stays plain", () => {
    expect(kinds(linkify("mysrc/a.ts and re/src/a.ts", ctx))).toEqual(["text"]);
  });
  it("two files with the same trailing name make the short form ambiguous", () => {
    const c = ctxOf([file("/r/x/util.ts"), file("/r/y/util.ts")]);
    expect(kinds(linkify("util.ts", c))).toEqual(["text"]);
    expect(kinds(linkify("x/util.ts", c))).toEqual(["file"]);
    expect(kinds(linkify("/r/y/util.ts", c))).toEqual(["file"]);
  });
  it("an exact key wins over being the suffix of a longer path", () => {
    const c = ctxOf([file("/r/a.ts"), file("/x/r/a.ts")]);
    const segs = linkify("/r/a.ts", c);
    expect(segs[0]).toMatchObject({ t: "file", hint: "/r/a.ts" });
  });
  it("in_corpus becomes an encoded artifact link, otherwise a file with a copy hint", () => {
    const c = ctxOf([
      file("/k/notes/a b.html", { in_corpus: true, kb: "my kb", source_relative: "notes/a b.html", title: "Notes" }),
      file("/k/other.ts"),
    ]);
    const art = linkify("notes/a b.html", c);
    // The space splits the token: only the unspaced forms are candidates.
    expect(art.some((s) => s.t === "artifact")).toBe(false);
    const c2 = ctxOf([file("/k/notes/a.html", { in_corpus: true, kb: "my kb", source_relative: "notes/a.html" })]);
    const seg = linkify("/k/notes/a.html", c2)[0]!;
    expect(seg).toEqual({ t: "artifact", text: "/k/notes/a.html", href: "/a/my%20kb/notes/a.html", hint: "/k/notes/a.html" });
    expect(linkify("/k/other.ts", c)[0]).toEqual({ t: "file", text: "/k/other.ts", hint: "/k/other.ts" });
  });
  it("an in_corpus file without a resolved source_relative is a plain file chip", () => {
    const c = ctxOf([file("/k/a.html", { in_corpus: true, kb: "k" })]);
    expect(linkify("/k/a.html", c)[0]!.t).toBe("file");
  });
  it("non-ASCII paths match", () => {
    const c = ctxOf([file("/r/città/é.ts")]);
    expect(kinds(linkify("vedi città/é.ts:3", c))).toEqual(["text", "file"]);
  });
});

describe("commits", () => {
  const ctx = commitsCtx([[SHA40, "fix: the thing"], ["abcdef1234567890abcdef1234567890abcdef12"]]);
  it("links a 7-char and a 40-char known sha, with the subject as hint", () => {
    const a = linkify("fixed in 0123456.", ctx);
    expect(a[1]).toEqual({ t: "commit", text: "0123456", hint: "fix: the thing" });
    const b = linkify(SHA40, ctx);
    expect(b).toEqual([{ t: "commit", text: SHA40, hint: "fix: the thing" }]);
    expect(linkify("abcdef1", ctx)[0]).toEqual({ t: "commit", text: "abcdef1" });
  });
  it("matches case-insensitively", () => {
    expect(linkify("0123456A", commitsCtx([["0123456a" + "0".repeat(32)]]))[0]!.t).toBe("commit");
  });
  it("a 6-char hex is never a commit", () => {
    expect(kinds(linkify("012345", ctx))).toEqual(["text"]);
  });
  it("an unknown sha stays plain", () => {
    expect(kinds(linkify("deadbeef", ctx))).toEqual(["text"]);
  });
  it("hex inside a longer word is plain", () => {
    expect(kinds(linkify("x0123456", ctx))).toEqual(["text"]);
    expect(kinds(linkify("0123456z", ctx))).toEqual(["text"]);
    expect(kinds(linkify("01234567890123456789012345678901234567890", ctx))).toEqual(["text"]);
  });
  it("a prefix shared by two shas stays plain until it is long enough", () => {
    const c = commitsCtx([["abcdef1" + "0".repeat(33)], ["abcdef1" + "f".repeat(33)]]);
    expect(kinds(linkify("abcdef1", c))).toEqual(["text"]);
    expect(kinds(linkify("abcdef10", c))).toEqual(["commit"]);
  });
  it("an abbreviated and a full form of one commit are not ambiguous", () => {
    const c = commitsCtx([["abcdef1"], ["abcdef1" + "2".repeat(33)]]);
    expect(kinds(linkify("abcdef1", c))).toEqual(["commit"]);
  });
  it("a hex-looking name inside a known file token is claimed by the file", () => {
    const c = ctxOf([file("/r/0123456.ts")], [[SHA40]]);
    expect(kinds(linkify("0123456.ts", c))).toEqual(["file"]);
  });
});

describe("linkPath", () => {
  const ctx = ctxOf([
    file("/r/src/a.ts"),
    file("/k/n.html", { in_corpus: true, kb: "k", source_relative: "n.html" }),
  ]);
  it("empty is null", () => expect(linkPath("", ctx)).toBeNull());
  it("exact, unique-suffix and in-corpus", () => {
    expect(linkPath("/r/src/a.ts", ctx)).toMatchObject({ t: "file", text: "/r/src/a.ts" });
    expect(linkPath("src/a.ts", ctx)).toMatchObject({ t: "file", text: "src/a.ts", hint: "/r/src/a.ts" });
    expect(linkPath("/k/n.html", ctx)).toMatchObject({ t: "artifact", href: "/a/k/n.html" });
  });
  it("is verbatim: a path with spaces is not tokenized", () => {
    const c = ctxOf([file("/r/my dir/a.ts")]);
    expect(linkPath("/r/my dir/a.ts", c)).toMatchObject({ t: "file", text: "/r/my dir/a.ts" });
  });
  it("no match is a plain text segment", () => {
    expect(linkPath("/nope.ts", ctx)).toEqual({ t: "text", text: "/nope.ts" });
  });
});

describe("totality", () => {
  const ctx = ctxOf([file("/r/src/a.ts"), file("/k/n.html", { in_corpus: true, kb: "k", source_relative: "n.html" })], [[SHA40, "s"]]);
  it("empty string is []", () => expect(linkify("", ctx)).toEqual([]));
  it("segments concatenate back to the input", () => {
    const inputs = [
      "plain words",
      "  leading and trailing  ",
      "https://e.com/a), src/a.ts:12-30; 0123456. /k/n.html!",
      `commit ${SHA40}\nnext line src/a.ts\n`,
      "a\u0000b src/a.ts \u0000",
      "emoji 😀 src/a.ts 😀 0123456",
      "((src/a.ts))",
      "src/a.ts:",
      "http://",
      ":::",
    ];
    for (const s of inputs) {
      const segs = linkify(s, ctx);
      expect(join(segs)).toBe(s);
      for (let i = 1; i < segs.length; i++) expect(segs[i]!.t === "text" && segs[i - 1]!.t === "text").toBe(false);
    }
  });
});

// CONVLINKS: dispatch act ids, session UUIDs, the injected code reader.
const SID = "11111111-2222-3333-4444-555555555555";
const OTHER = "0a1b2c3d-4e5f-4a6b-8c7d-9e0f1a2b3c4d";
const idCtx = (over: Partial<LinkCtx> = {}): LinkCtx => ({ ...EMPTY_CTX, sid: SID, dispatch: { enabled: true }, ...over });

describe("dispatch act ids", () => {
  it("links d-<digits> as the board filtered by this session and addressed to that act, word-boundary anchored", () => {
    const c = idCtx();
    for (const s of ["d-12", "see d-3.", "(d-7)", "d-1, d-2"]) {
      const segs = linkify(s, c);
      const d = segs.filter((x) => x.t === "dispatch");
      expect(d.length, s).toBeGreaterThan(0);
      for (const x of d) expect(x.go).toBe(`/dispatch?session=${SID}&act=${x.text}`);
      expect(join(segs)).toBe(s);
    }
    expect(linkify("see d-3.", c).map((x) => x.text)).toEqual(["see ", "d-3", "."]);
  });

  it("never links a lookalike", () => {
    for (const s of ["d-", "d-x", "ad-5", "d-5-x", "d-5a", "x_d-5", "d-5_", "D-5"]) {
      expect(kinds(linkify(s, idCtx())), s).toEqual(["text"]);
    }
  });

  it("is plain text when dispatch is disabled, absent, or the session is unknown", () => {
    expect(kinds(linkify("d-3", idCtx({ dispatch: { enabled: false } })))).toEqual(["text"]);
    expect(kinds(linkify("d-3", { ...EMPTY_CTX, sid: SID }))).toEqual(["text"]);
    expect(kinds(linkify("d-3", { ...EMPTY_CTX, dispatch: { enabled: true } }))).toEqual(["text"]);
  });

  it("resolveDispatch answers only a whole token", () => {
    expect(resolveDispatch("d-4", idCtx())?.t).toBe("dispatch");
    expect(resolveDispatch("d-4", idCtx())?.go).toBe(`/dispatch?session=${SID}&act=d-4`);
    expect(resolveDispatch("d-4", idCtx())?.hint).toContain("d-4");
    expect(resolveDispatch("see d-4", idCtx())).toBeNull();
    expect(resolveDispatch("d-4", EMPTY_CTX)).toBeNull();
  });
});

describe("session ids", () => {
  it("links a canonical UUID of any case to /sessions/:sid", () => {
    for (const u of [OTHER, OTHER.toUpperCase()]) {
      const segs = linkify(`resume ${u} now`, idCtx());
      expect(kinds(segs)).toEqual(["text", "session", "text"]);
      expect(segs[1]!.go).toBe(`/sessions/${u}`);
    }
  });

  it("never links a prefix, a near miss, or a dashed continuation", () => {
    for (const s of [OTHER.slice(0, 35), OTHER + "3", `${OTHER}-extra`, `${OTHER}extra`, OTHER.slice(0, 18), "0a1b2c3d-4e5f-4a6b-8c7d"]) {
      expect(kinds(linkify(s, idCtx())), s).toEqual(["text"]);
    }
    expect(kinds(linkify("uuid-extra", idCtx()))).toEqual(["text"]);
  });

  it("leaves this conversation's own id plain, and works with no files or commits", () => {
    expect(kinds(linkify(SID, idCtx()))).toEqual(["text"]);
    expect(kinds(linkify(SID.toUpperCase(), idCtx()))).toEqual(["text"]);
    expect(kinds(linkify(OTHER, { ...EMPTY_CTX }))).toEqual(["session"]);
    expect(resolveSessionId(OTHER, EMPTY_CTX)?.t).toBe("session");
    expect(resolveSessionId(`x ${OTHER}`, EMPTY_CTX)).toBeNull();
  });

  it("is not split by the commit rule", () => {
    const c: LinkCtx = { ...idCtx(), commits: new Set(["0a1b2c3d" + "0".repeat(32)]), commitSubjects: new Map() };
    expect(kinds(linkify(OTHER, c))).toEqual(["session"]);
  });
});

describe("scan order and masking", () => {
  it("a url holding a UUID or d-1 stays one url span", () => {
    const u = `https://e.com/s/${OTHER}/d-1?x=d-2`;
    const segs = linkify(`go ${u} then d-9`, idCtx());
    expect(kinds(segs)).toEqual(["text", "url", "text", "dispatch"]);
    expect(segs[1]!.text).toBe(u);
  });

  it("a file path holding an id stays one file chip", () => {
    const f = file(`/r/out/${OTHER}.json`);
    const segs = linkify(`read /r/out/${OTHER}.json`, { ...ctxOf([f]), sid: SID });
    expect(kinds(segs)).toEqual(["text", "file"]);
  });

  it("text identity holds with and without a resolver", () => {
    const f = file("/r/src/a.ts");
    const reader = { codeUrl: "https://code.example", repoFor: () => ({ repo: "r", rel: "src/a.ts" }) };
    const plain = { ...ctxOf([f], [["abcdef1"]]), sid: SID, dispatch: { enabled: true } };
    const withReader = { ...plain, codeReader: reader };
    const inputs = [
      `d-1 ${OTHER} src/a.ts:42 abcdef1 https://e.com/${OTHER}`,
      "",
      "d-1d-2",
      `${OTHER}${OTHER}`,
      `(d-3) [${OTHER}] "src/a.ts:1-9",`,
      "line\nd-4\n" + OTHER + "\n",
      "😀 d-5 😀",
      "src/a.ts:12.",
      "d-",
      "a\u0000d-6",
      `${SID} d-7 ${SID.toUpperCase()}`,
      "uuid-extra d-8-x",
    ];
    for (const c of [plain, withReader, EMPTY_CTX]) for (const s of inputs) expect(join(linkify(s, c)), s).toBe(s);
  });
});

describe("code reader (injected resolver)", () => {
  const f = file("/r/src/a.ts");
  const reader = (codeUrl = "https://code.example"): LinkCtx["codeReader"] => ({
    codeUrl,
    repoFor: (p) => (p === "/r/src/a.ts" ? { repo: "my repo", rel: "src/a.ts" } : null),
  });

  it("builds exactly codeReaderUrl, with the start line of a suffix", () => {
    const c = { ...ctxOf([f]), codeReader: reader() };
    expect(linkify("src/a.ts:42", c)[0]!.href).toBe(codeReaderUrl("https://code.example", "my repo", "src/a.ts", 42));
    expect(linkify("src/a.ts:42", c)[0]!.href).toContain("?line=42");
    expect(linkify("src/a.ts:42-50", c)[0]!.href).toBe(codeReaderUrl("https://code.example", "my repo", "src/a.ts", 42));
    expect(linkify("src/a.ts", c)[0]!.href).toBe(codeReaderUrl("https://code.example", "my repo", "src/a.ts"));
    expect(linkify("src/a.ts", c)[0]!.href).not.toContain("line=");
  });

  it("an unsafe codeUrl yields no href", () => {
    const c = { ...ctxOf([f]), codeReader: reader("javascript:alert(1)//") };
    expect(linkify("src/a.ts", c)[0]).toEqual({ t: "file", text: "src/a.ts", hint: "/r/src/a.ts" });
  });

  it("no resolver, or a resolver that does not know the path: a copy chip with no href", () => {
    expect(linkify("src/a.ts", ctxOf([f]))[0]!.href).toBeUndefined();
    const c = { ...ctxOf([file("/r/other.ts")]), codeReader: reader() };
    expect(linkify("/r/other.ts", c)[0]!.href).toBeUndefined();
  });

  it("an in-corpus file keeps its artifact permalink and never asks the resolver", () => {
    const art = file("/k/notes/a.html", { in_corpus: true, kb: "k", source_relative: "notes/a.html" });
    const c = { ...ctxOf([art]), codeReader: { codeUrl: "https://code.example", repoFor: () => ({ repo: "x", rel: "y" }) } };
    expect(linkify("/k/notes/a.html", c)[0]!.t).toBe("artifact");
  });

  it("a commit chip never gets an href", () => {
    expect(linkify("abcdef1", { ...commitsCtx([["abcdef1"]]), codeReader: reader() })[0]).toEqual({ t: "commit", text: "abcdef1" });
  });
});

describe("declared repo map (CONVREADER)", () => {
  const FULL = "abcdef1234567890abcdef1234567890abcdef12";
  const f = file("/work/example/src/a.rs");
  const reader = (codeUrl = "https://code.example") =>
    buildCodeReader({
      codeUrl,
      codeRepos: { "/work/example": "example" },
      commits: [{ sha: FULL.slice(0, 7), sha_full: FULL, repo_root: "/work/example" }],
    })!;
  const withReader = (over: Partial<LinkCtx> = {}): LinkCtx => ({
    ...ctxOf([f], [[FULL, "subject"]]),
    codeReader: reader(),
    ...over,
  });

  it("a file chip href equals codeReaderUrl, with :42 and :10-20 start lines", () => {
    const base = codeReaderUrl("https://code.example", "example", "src/a.rs");
    expect(linkify("src/a.rs", withReader())[0]!.href).toBe(base);
    expect(linkify("src/a.rs:42", withReader())[0]!.href).toBe(codeReaderUrl("https://code.example", "example", "src/a.rs", 42));
    expect(linkify("/work/example/src/a.rs:10-20", withReader())[0]!.href).toBe(
      codeReaderUrl("https://code.example", "example", "src/a.rs", 10),
    );
  });

  it("a commit chip opens commitHref with the FULL sha, even for an abbreviated token", () => {
    const want = commitHref("https://code.example", "example", FULL);
    expect(linkify(FULL.slice(0, 7), withReader())[0]!.href).toBe(want);
    expect(linkify(FULL, withReader())[0]!.href).toBe(want);
    expect(want).toContain(`/~commit/${FULL}`);
  });

  it("a commit whose repo root is not declared stays a copy chip that says why", () => {
    const r = buildCodeReader({
      codeUrl: "https://code.example",
      codeRepos: { "/work/example": "example" },
      commits: [{ sha_full: FULL, repo_root: "/work/example-worktree" }],
    })!;
    const seg = linkify(FULL.slice(0, 7), withReader({ codeReader: r }))[0]!;
    expect(seg.href).toBeUndefined();
    expect(seg.why).toBe(MISS_NO_COMMIT_REPO);
  });

  it("a commit row with no recorded repo root says so instead of the undeclared-root sentence", () => {
    const r = buildCodeReader({ codeUrl: "https://code.example", codeRepos: { "/work/example": "example" }, commits: [{ sha_full: FULL }] })!;
    const seg = linkify(FULL.slice(0, 7), withReader({ codeReader: r }))[0]!;
    expect(seg.href).toBeUndefined();
    expect(seg.why).toBe(MISS_COMMIT_NO_ROOT);
  });

  it("a file of a copy opens at its branch and line, and says that it is the committed text", () => {
    const r = buildCodeReader({
      codeUrl: "https://code.example",
      codeRepos: { "/work/example": "example" },
      copies: [{ folder: "/work/login", main: "/work/example", branch: "fix/login", uncommitted: [] }],
    })!;
    const seg = linkify("/work/login/src/a.rs:42", withReader({ ...ctxOf([file("/work/login/src/a.rs")]), codeReader: r }))[0]!;
    expect(seg.href).toBe("https://code.example/r/example/src/a.rs?ref=fix%2Flogin&line=42");
    expect(seg.hint).toBe("/work/login/src/a.rs, as committed on fix/login");
  });

  it("an unsafe codeUrl yields no href on either kind", () => {
    const c = withReader({ codeReader: reader("javascript:alert(1)//") });
    expect(linkify("src/a.rs", c)[0]!.href).toBeUndefined();
    expect(linkify(FULL.slice(0, 7), c)[0]!.href).toBeUndefined();
  });

  it("noReaderReason is carried on a copy chip; with no override the default sentence stays in the UI", () => {
    const c: LinkCtx = { ...ctxOf([f], [[FULL]]), noReaderReason: "No code_repos map is declared" };
    expect(linkify("src/a.rs", c)[0]!.why).toBe("No code_repos map is declared");
    expect(linkify(FULL.slice(0, 7), c)[0]!.why).toBe("No code_repos map is declared");
    expect(linkify("src/a.rs", ctxOf([f]))[0]!.why).toBeUndefined();
    expect(NO_CODE_READER).toContain("No code reader");
  });

  it("a path outside every root is a miss that carries the resolver's reason", () => {
    const seg = linkify("/work/other/b.rs", withReader({ ...ctxOf([file("/work/other/b.rs")]) , codeReader: reader() }))[0]!;
    expect(seg.href).toBeUndefined();
    expect(seg.why).toContain("code_repos");
  });
});

describe("pure module", () => {
  it("convLinks.ts imports no React", () => {
    const fs = (globalThis as unknown as { process: { getBuiltinModule(n: string): { readFileSync(p: string, e: "utf8"): string } } }).process.getBuiltinModule("node:fs");
    const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);
    const src = fs.readFileSync(dir + "convLinks.ts", "utf8");
    expect(/from\s+["'](react|react-dom|react-router-dom|@kb\/ui)[^"']*["']/.test(src)).toBe(false);
    expect(/from\s+["'][^"']*\.tsx["']/.test(src)).toBe(false);
  });
});
