// @vitest-environment jsdom
//
// WINDOWS: the title of a window that is about one project or group.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useNavigate, type NavigateFunction } from "react-router-dom";

const m = vi.hoisted(() => ({
  identity: { terminal_admitted: true } as { terminal_admitted: boolean } | null,
  terms: { terms: [] as unknown[], isLoading: false, isError: false },
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => m.identity }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

import { resetAttentionForTest, setAttentionCount, setExtraAttention, useDocumentTitle } from "../../hooks/useDocumentTitle";
import { resetPlacesForTest } from "../groups/heldPlaces";
import { GROUPS_KEY } from "../groups/groupsApi";
import { __resetMarks, setMarks } from "../notify/attention";
import { ScopeKeeper } from "./ScopeKeeper";
import { fixtureTerms } from "./switchTestKit";

const G = "g_0123456789ab";
let go: NavigateFunction;

function Page({ title }: { title: string }) {
  useDocumentTitle(title);
  go = useNavigate();
  return null;
}
function mount(at: string, title = "Terminals") {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[at]}>
        <ScopeKeeper />
        <Page title={title} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return qc;
}
const asks = { asks: true, finishedUnseen: false };

beforeEach(() => {
  resetAttentionForTest();
  resetPlacesForTest();
  localStorage.clear();
  document.title = "kb";
  m.identity = { terminal_admitted: true };
  m.terms = { terms: fixtureTerms(), isLoading: false, isError: false };
  vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
});
afterEach(() => {
  cleanup();
  act(() => __resetMarks());
  vi.unstubAllGlobals();
});

describe("the title of a window", () => {
  it("begins with its project and counts its own terminals only", () => {
    mount("/terminals?project=p1");
    expect(document.title).toBe("p1: Terminals \u00b7 kb");
    // One of its own asks, two of another project's do. The app counts all three.
    act(() => {
      setMarks({ a: asks, c: asks, e: asks });
      setAttentionCount(3);
    });
    expect(document.title).toBe("p1: (1) Terminals \u00b7 kb");
    act(() => setMarks({ a: asks, b: { asks: false, finishedUnseen: true } }));
    expect(document.title).toBe("p1: (2) Terminals \u00b7 kb");
    act(() => __resetMarks());
    expect(document.title).toBe("p1: Terminals \u00b7 kb");
  });

  it("the badge of the installed app stays the total of all windows", () => {
    const badge = vi.fn(async () => {});
    Object.defineProperty(navigator, "setAppBadge", { configurable: true, value: badge });
    mount("/terminals?project=p1");
    act(() => {
      setAttentionCount(2);
      setExtraAttention(1);
    });
    delete (navigator as { setAppBadge?: unknown }).setAppBadge;
    expect(badge).toHaveBeenLastCalledWith(3);
    expect(document.title).toBe("p1: Terminals \u00b7 kb");
  });

  it("a window of everything, a page that names no choice and a person without terminals have today's title", () => {
    mount("/terminals");
    act(() => setAttentionCount(2));
    expect(document.title).toBe("(2) Terminals \u00b7 kb");
    act(() => void go("/terminals?project=p1"));
    expect(document.title).toBe("p1: Terminals \u00b7 kb");
    act(() => void go("/sessions"));
    expect(document.title).toBe("(2) Terminals \u00b7 kb");
    cleanup();
    m.identity = { terminal_admitted: false };
    mount("/terminals?project=p1");
    expect(document.title).toBe("(2) Terminals \u00b7 kb");
  });

  it("a group is called by its name, never by its id, as soon as something says it", async () => {
    const qc = mount(`/terminals?group=${G}`);
    expect(document.title).toBe("Terminals \u00b7 kb");
    act(() => qc.setQueryData(GROUPS_KEY, { rev: 1, groups: [{ id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: true, heading: true }] }));
    await waitFor(() => expect(document.title).toBe("Fonts: Terminals \u00b7 kb"));
  });
});
