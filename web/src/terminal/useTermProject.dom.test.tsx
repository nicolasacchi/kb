// @vitest-environment jsdom
// BINDFIX — the project of a terminal's session comes from its card; the
// ten-request detail bundle is read only when a caller asks for it, or when the
// card cannot name the project.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import type { ReactNode } from "react";

const m = vi.hoisted(() => ({
  card: { card: null as unknown, loading: false, error: null as string | null },
  detail: { detail: null as unknown, loading: false },
  /** Every session id the detail hook was asked for (null = held off, no request). */
  detailSids: [] as (string | null)[],
}));
vi.mock("../hooks/useSessionCard", () => ({ useSessionCard: () => m.card }));
vi.mock("../hooks/useSessions", () => ({
  useSessionDetail: (sid: string | null) => {
    m.detailSids.push(sid);
    return sid === null ? { detail: null, loading: false } : m.detail;
  },
}));

import { useTermProject, type TermProjectOptions } from "./useTermProject";
import { TermRailContext, type TermRailContextValue } from "./rail/context";

const SID = "sid-1";
const captured = (slug?: string) => ({
  schema: "kb-session-card/1",
  summary: { available: true, display_name: "x", harness: "claude", ...(slug === undefined ? {} : { project_slug: slug }) },
});

function run(rail: Partial<TermRailContextValue>, opts?: TermProjectOptions) {
  const value = { termId: "t1", harness: "claude", ...rail } as TermRailContextValue;
  const wrapper = ({ children }: { children: ReactNode }) => <TermRailContext.Provider value={value}>{children}</TermRailContext.Provider>;
  return renderHook(() => useTermProject(opts), { wrapper });
}
/** True when the detail bundle was requested for any session. */
const detailRequested = (): boolean => m.detailSids.some((s) => s !== null);

beforeEach(() => {
  m.card = { card: captured("demo"), loading: false, error: null };
  m.detail = { detail: { project_slug: "demo", source_relative: "sessions/x.html" }, loading: false };
  m.detailSids = [];
});
afterEach(cleanup);

describe("useTermProject", () => {
  it("a captured card names the project and the detail bundle is never requested", () => {
    const { result, rerender } = run({ sid: SID, cwd: "/work/elsewhere" });
    rerender();
    expect(result.current).toMatchObject({ project: "demo", state: "captured", loading: false, failed: false, detail: null });
    expect(detailRequested()).toBe(false);
  });

  it("a captured session without a project asks nothing more and names none", () => {
    m.card = { card: captured(), loading: false, error: null };
    const { result } = run({ sid: SID, cwd: "/work/elsewhere" });
    expect(result.current).toMatchObject({ project: null, state: "captured", loading: false, failed: false });
    expect(detailRequested()).toBe(false);
  });

  it("detail: true loads the bundle, waits on it and answers its fields", () => {
    m.detail = { detail: null, loading: true };
    const { result, rerender } = run({ sid: SID }, { detail: true });
    expect(m.detailSids).toContain(SID);
    expect(result.current).toMatchObject({ project: null, state: "captured", loading: true, detail: null, detailLoading: true });

    m.detail = { detail: { project_slug: "demo", source_relative: "sessions/x.html" }, loading: false };
    rerender();
    expect(result.current).toMatchObject({ project: "demo", state: "captured", loading: false, failed: false });
    expect(result.current.detail).toMatchObject({ source_relative: "sessions/x.html" });
  });

  it("detail: true with a bundle that did not load is a failure, as before", () => {
    m.detail = { detail: null, loading: false };
    const { result } = run({ sid: SID, cwd: "/work/own" }, { detail: true });
    expect(result.current).toMatchObject({ project: "own", state: "captured", loading: false, failed: true });
  });

  it("a card that failed lets the detail name the project", () => {
    m.card = { card: null, loading: false, error: "500" };
    const { result } = run({ sid: SID });
    expect(m.detailSids).toContain(SID);
    expect(result.current).toMatchObject({ project: "demo", state: "captured", failed: false });
  });

  it("a card that failed with no detail either is an unknown, failed session on the cwd project", () => {
    m.card = { card: null, loading: false, error: "500" };
    m.detail = { detail: null, loading: false };
    const { result } = run({ sid: SID, cwd: "/work/own" });
    expect(result.current).toMatchObject({ project: "own", state: "unknown", loading: false, failed: true });
  });

  it("a card without a summary lane (an older daemon) falls back to the detail", () => {
    m.card = { card: { schema: "kb-session-card/1" }, loading: false, error: null };
    const { result } = run({ sid: SID });
    expect(m.detailSids).toContain(SID);
    expect(result.current).toMatchObject({ project: "demo", state: "captured" });
  });

  it("while the card loads nothing else is requested, whoever asks", () => {
    m.card = { card: null, loading: true, error: null };
    const { result } = run({ sid: SID, cwd: "/work/own" }, { detail: true });
    expect(result.current).toMatchObject({ project: null, state: "unknown", loading: true, failed: false });
    expect(detailRequested()).toBe(false);
  });

  it("a live-only card is pending on the card's slug and never requests the detail", () => {
    m.card = { card: { schema: "kb-session-card/1", capture_pending: true, summary: { available: false, project_slug: "live-proj" } }, loading: false, error: null };
    const { result } = run({ sid: SID, cwd: "/work/own" }, { detail: true });
    expect(result.current).toMatchObject({ project: "live-proj", state: "pending", loading: false, failed: false });
    expect(detailRequested()).toBe(false);
  });

  it("a presumed binding takes the cwd project, never the guessed session's, and requests no detail", () => {
    m.card = { card: captured("guessed-proj"), loading: false, error: null };
    const { result } = run({ sid: SID, presumed: true, cwd: "/work/own" });
    expect(result.current).toMatchObject({ project: "own", state: "captured", presumed: true, loading: false, failed: false });
    expect(detailRequested()).toBe(false);
  });

  it("an unbound terminal is the cwd project with no session read", () => {
    const { result } = run({ cwd: "/work/own" }, { detail: true });
    expect(result.current).toMatchObject({ project: "own", state: "none", loading: false, failed: false });
    expect(detailRequested()).toBe(false);
  });
});
