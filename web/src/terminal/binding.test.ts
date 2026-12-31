import { describe, expect, it } from "vitest";
import type { TermRow } from "../api/terms";
import { cwdBasename, cwdProject, folderProject, projectFor, resolveBinding } from "./binding";
import { joinHub } from "./hub/termHub";
import { resumeToken, rowActions } from "./hub/hubActions";
import type { LiveStatusRow } from "../api/generated/LiveStatusRow";

const term = (o: Partial<TermRow> = {}): TermRow => ({
  id: "t1",
  harness: "claude",
  cwd: "/w/demo",
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});

describe("resolveBinding", () => {
  it("a verified session id wins over a hint", () => {
    const b = resolveBinding(term({ session_id: "verified", session_hint: { session_id: "guess", via: "cwd" } }));
    expect(b).toEqual({ sid: "verified", presumed: false, cwd: "/w/demo" });
  });
  it("a hint on an unbound row is a presumed binding", () => {
    const b = resolveBinding(term({ session_hint: { session_id: "guess", via: "cwd" } }));
    expect(b).toEqual({ sid: "guess", presumed: true, cwd: "/w/demo" });
  });
  it("nothing, an empty id, a null hint or another `via` is no binding", () => {
    expect(resolveBinding(undefined)).toEqual({ presumed: false });
    expect(resolveBinding(term()).sid).toBeUndefined();
    expect(resolveBinding(term({ session_id: "" })).sid).toBeUndefined();
    expect(resolveBinding(term({ session_hint: null })).sid).toBeUndefined();
    expect(resolveBinding(term({ session_hint: { session_id: "", via: "cwd" } })).sid).toBeUndefined();
    const other = { session_id: "g", via: "pid" } as unknown as TermRow["session_hint"];
    expect(resolveBinding(term({ session_hint: other })).presumed).toBe(false);
    expect(resolveBinding(term({ session_hint: other })).sid).toBeUndefined();
  });
  it("carries the project the server names by the folder, with or without a session", () => {
    const copy = { cwd: "/t/login", project: "shop", project_slug: "my-app" };
    expect(resolveBinding(term(copy)).project).toBe("my-app");
    expect(resolveBinding(term({ ...copy, session_id: "s" })).project).toBe("my-app");
    expect(resolveBinding(term({ ...copy, session_hint: { session_id: "g", via: "cwd" } })).project).toBe("my-app");
    expect(resolveBinding(term({ project_slug: "../x" })).project).toBeUndefined();
  });
  it("an empty cwd is not carried", () => {
    expect(resolveBinding(term({ cwd: "" })).cwd).toBeUndefined();
  });
});

describe("cwd project", () => {
  it("is the last segment, trailing slashes trimmed (the server's derive_project rule)", () => {
    expect(cwdBasename("/w/demo")).toBe("demo");
    expect(cwdBasename("/w/demo///")).toBe("demo");
    expect(cwdBasename("/")).toBeNull();
    expect(cwdBasename(undefined)).toBeNull();
  });
  it("must also be a valid project slug", () => {
    expect(cwdProject("/w/demo/")).toBe("demo");
    expect(cwdProject("/w/My.Repo")).toBeNull();
    expect(cwdProject("/w/Upper")).toBeNull();
  });
});

it("folderProject is the server's name, else the folder's own", () => {
  expect(folderProject({ project: "my-app", cwd: "/t/login" })).toBe("my-app");
  expect(folderProject({ cwd: "/t/login" })).toBe("login");
  expect(folderProject({ cwd: "/w/My_App" })).toBeNull();
});

describe("projectFor", () => {
  it("a verified binding prefers the card's slug, else the cwd basename", () => {
    expect(projectFor({ presumed: false, cardSlug: "from-card", cwd: "/w/demo" })).toBe("from-card");
    expect(projectFor({ presumed: false, cardSlug: undefined, cwd: "/w/demo/" })).toBe("demo");
    expect(projectFor({ presumed: false, cardSlug: "", cwd: "/w/demo" })).toBe("demo");
  });
  it("an invalid slug is null, never silently replaced", () => {
    expect(projectFor({ presumed: false, cardSlug: "My.Repo", cwd: "/w/demo" })).toBeNull();
    expect(projectFor({ presumed: false, cwd: "/w/My.Repo" })).toBeNull();
    expect(projectFor({ presumed: false })).toBeNull();
  });
  it("a presumed binding takes its project from the cwd, never the guessed session's card", () => {
    expect(projectFor({ presumed: true, cardSlug: "guessed-session-project", cwd: "/w/demo" })).toBe("demo");
    expect(projectFor({ presumed: true, cardSlug: "guessed-session-project" })).toBeNull();
  });
});

describe("a hint never reaches the hub, resume or attention", () => {
  const hinted = term({ session_hint: { session_id: "guess", via: "cwd" } });
  const live = { session_id: "guess", blocked: true, state: "waiting" } as unknown as LiveStatusRow;
  it("the hub join leaves a hint-only row unbound (no live row, so no attention mark)", () => {
    const [r] = joinHub([hinted], [live], { labels: {}, pins: new Set() });
    expect(r.live).toBeNull();
  });
  it("a hint-only row yields no resume token", () => {
    const [r] = joinHub([term({ pane_dead: true, session_hint: { session_id: "guess", via: "cwd" } })], [], {
      labels: {},
      pins: new Set(),
    });
    expect(resumeToken(r)).toBeNull();
    expect(rowActions(r).restart.ok).toBe(false);
  });
});
