// @vitest-environment jsdom
//
// PH2SHELLB - the command palette: the desktop markup stays as it was, the phone gets a Back
// button, a platform close request, no footer and a See-all icon in the head.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import Cmdk from "./Cmdk";

const search = vi.hoisted(() => ({
  state: { hits: [] as unknown[], ms: 0, embedMs: 0, cacheHit: false, loading: false, error: null as string | null },
}));

vi.mock("../hooks/useSearch", () => ({ useSearch: () => search.state }));
vi.mock("../hooks/useDocumentKb", () => ({ useNavKb: () => "docs" }));
vi.mock("../hooks/useKbs", () => ({ useKbs: () => ({ data: [] }) }));
vi.mock("../hooks/useCodeUrlForKb", () => ({ useCodeUrlForKb: () => null }));
vi.mock("../hooks/useNavState", () => ({ useNavItems: () => [] }));
vi.mock("../hooks/useArtifactHost", () => ({ useIdentity: () => null }));
vi.mock("../hooks/useDispatch", () => ({ useDispatchEnabled: () => false }));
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

  it("names the Worklog as the menu does, and still finds it by the word sessions", () => {
    const { container, getByText } = mount();
    fireEvent.change(container.querySelector(".cmdk__head input")!, { target: { value: "sessions" } });
    expect(getByText("Worklog: what was done")).toBeTruthy();
  });
});

class FakeCloseWatcher {
  static all: FakeCloseWatcher[] = [];
  oncancel: ((e: Event) => void) | null = null;
  onclose: ((e: Event) => void) | null = null;
  constructor() {
    FakeCloseWatcher.all.push(this);
  }
  requestClose() {
    this.onclose?.(new Event("close"));
  }
  close() {}
  destroy() {}
}

describe("Cmdk on a phone", () => {
  beforeEach(() => {
    stubMedia(true);
    FakeCloseWatcher.all = [];
    (window as unknown as { CloseWatcher: unknown }).CloseWatcher = FakeCloseWatcher;
  });

  it("leads the head with a Back button that closes, and drops the footer", () => {
    const { container, onClose } = mount();
    const head = container.querySelector(".cmdk__head")!;
    const back = head.firstElementChild as HTMLButtonElement;
    expect(back.getAttribute("data-testid")).toBe("cmdk-back");
    expect(back.getAttribute("aria-label")).toBe("Back");
    expect(container.querySelector(".cmdk__foot")).toBeNull();
    expect(container.querySelector(".cmdk__seeall")).toBeNull();
    fireEvent.click(back);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("keeps the input name, shortens the placeholder, and puts See-all in the head", () => {
    const { container } = mount();
    const input = container.querySelector(".cmdk__head input")!;
    expect(input.getAttribute("aria-label")).toBe("search query");
    expect(input.getAttribute("placeholder")).toBe("Search");
    const seeAll = container.querySelector('[data-testid="cmdk-seeall"]')!;
    expect(seeAll.getAttribute("aria-label")).toBe("See all in Search");
    expect(container.querySelector(".cmdk__head")!.contains(seeAll)).toBe(true);
  });

  it("closes on the platform close request", () => {
    const { onClose } = mount();
    expect(FakeCloseWatcher.all).toHaveLength(1);
    FakeCloseWatcher.all[0].requestClose();
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("states the result count in a visible status line", () => {
    search.state = { ...search.state, hits: [
        { id: "a", title: "A", source_relative: "a.html" },
        { id: "b", title: "B", source_relative: "b.html" },
      ] as unknown[], ms: 12 };
    const { container } = mount();
    const count = container.querySelector(".cmdk__count")!;
    expect(count.getAttribute("role")).toBe("status");
    expect(count.getAttribute("aria-live")).toBe("polite");
    expect(count.textContent).toBe("2 results · 12ms");
  });
});
