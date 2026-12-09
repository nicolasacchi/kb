// @vitest-environment jsdom
//
// PH2SHELLB - the command palette: the desktop markup stays as it was, the phone gets a Back
// button, a platform close request, no footer and a See-all icon in the head.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Cmdk from "./Cmdk";

const search = vi.hoisted(() => ({
  state: { hits: [] as unknown[], ms: 0, embedMs: 0, cacheHit: false, loading: false, error: null as string | null },
}));

vi.mock("../hooks/useSearch", () => ({ useSearch: () => search.state }));
vi.mock("../hooks/useActiveKb", () => ({ useExplicitKb: () => "docs" }));
vi.mock("../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));
vi.mock("../hooks/useNavState", () => ({ useNavItems: () => [] }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../api/client", () => ({
  fetchKbs: vi.fn(async () => []),
  fetchRecall: vi.fn(async () => ({ hits: [] })),
  lookupArtifact: vi.fn(async () => ({})),
}));
vi.mock("../api/notes", () => ({ fetchNotesAll: vi.fn(async () => ({ notes: [] })) }));
vi.mock("../api/sessions", () => ({ fetchSessions: vi.fn(async () => []) }));
vi.mock("../api/history", () => ({ fetchHistory: vi.fn(async () => []), recordSearch: vi.fn() }));

function stubMedia(mobile: boolean) {
  window.matchMedia = ((q: string) => ({
    matches: q.includes("max-width") ? mobile : false,
    media: q,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
    onchange: null,
  })) as unknown as typeof window.matchMedia;
}

function mount(onClose = vi.fn()) {
  const r = render(
    <MemoryRouter initialEntries={["/"]}>
      <Cmdk kb="docs" onClose={onClose} />
    </MemoryRouter>,
  );
  return { ...r, onClose };
}

beforeEach(() => {
  search.state = { hits: [], ms: 0, embedMs: 0, cacheHit: false, loading: false, error: null };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
});

describe("Cmdk desktop markup (unchanged)", () => {
  beforeEach(() => stubMedia(false));

  it("keeps the long placeholder, the footer, the text See-all and no Back button", () => {
    const { container } = mount();
    const head = container.querySelector(".cmdk__head")!;
    expect(head.firstElementChild?.tagName).toBe("INPUT");
    expect(head.querySelector("input")?.getAttribute("placeholder")).toBe(
      "Search artifacts (Tab to cycle modes, Esc to close)",
    );
    expect(head.querySelectorAll("button")).toHaveLength(1);
    expect(container.querySelector('[data-testid="cmdk-back"]')).toBeNull();
    const foot = container.querySelector(".cmdk__foot")!;
    expect(foot).not.toBeNull();
    expect(foot.querySelector(".cmdk__seeall")?.textContent).toBe("See all in Search →");
    expect(foot.querySelector(".cmdk__counter")?.getAttribute("role")).toBe("status");
    expect(foot.querySelector(".cmdk__keys")).not.toBeNull();
    expect(container.querySelector(".cmdk__count")).toBeNull();
  });
});
