// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import WaitingChip from "./WaitingChip";
import { fetchLiveStatus, type LiveStatusRow } from "../../api/sessions";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { resetAttentionForTest } from "../../hooks/useDocumentTitle";

const id = vi.hoisted(() => ({ admitted: false }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: id.admitted }) }));

vi.mock("../../api/sessions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../api/sessions")>();
  return {
    ...actual,
    fetchLiveStatus: vi.fn(),
  };
});

function row(overrides: Partial<LiveStatusRow> & Pick<LiveStatusRow, "session_id">): LiveStatusRow {
  return {
    harness: "claude",
    holder: "human",
    state: "waiting",
    source: "hook",
    confidence: "observed",
    since_unix: 1_800_000_000,
    since_secs: 0,
    resume: `claude -r ${overrides.session_id}`,
    blocked: false,
    ...overrides,
  };
}

function renderChip() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const page = render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter>
        <WaitingChip />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  return { ...page, queryClient };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  id.admitted = false;
});

describe("WaitingChip", () => {
  it("renders nothing (no DOM node) when nobody is waiting", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "working" }),
    ]);
    const { container } = renderChip();
    await waitFor(() => expect(fetchLiveStatus).toHaveBeenCalled());
    expect(container.firstChild).toBeNull();
    expect(screen.queryByTestId("header-waiting")).toBeNull();
  });

  it("renders nothing when the fleet is empty", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([]);
    const { container } = renderChip();
    await waitFor(() => expect(fetchLiveStatus).toHaveBeenCalled());
    expect(container.firstChild).toBeNull();
  });

  it("shows the count when N sessions are waiting, and links to where they are listed", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "waiting" }),
      row({ session_id: "b", state: "cold" }),
      row({ session_id: "c", state: "working" }),
    ]);
    renderChip();
    await waitFor(() => {
      expect(screen.getByTestId("header-waiting")).toBeTruthy();
    });
    const chip = screen.getByTestId("header-waiting");
    expect(chip.textContent).toContain("2");
    expect(chip.getAttribute("href")).toBe("/sessions#running-elsewhere");
  });

  it("OL IDEA1: blocked only -> 'N blocked', danger class, links to where they are listed", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "working", holder: "agent", blocked: true }),
    ]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    const chip = screen.getByTestId("header-waiting");
    expect(chip.textContent).toBe("1 blocked");
    expect(chip.getAttribute("href")).toBe("/sessions#running-elsewhere");
    expect(chip.className).toBe("kb-ibtn kb-ibtn--warn kb-ibtn--word kb-waiting kb-waiting--blocked");
    expect(chip.hasAttribute("data-kb-blocked")).toBe(true);
    expect(chip.getAttribute("aria-label")).toBe("1 blocked: 1 session blocked on you");
  });

  it("OL IDEA1: blocked + waiting -> both counts and the plural aria text", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "working", holder: "agent", blocked: true }),
      row({ session_id: "b", state: "stalled", holder: "agent", blocked: true }),
      row({ session_id: "c", state: "waiting" }),
    ]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    const chip = screen.getByTestId("header-waiting");
    expect(chip.textContent).toBe("2 blocked · 1 waiting");
    expect(chip.getAttribute("title")).toBe("2 sessions blocked on you · 1 waiting on you");
    expect(chip.getAttribute("aria-label")).toBe(
      "2 blocked · 1 waiting: 2 sessions blocked on you · 1 waiting on you",
    );
  });

  it("DKSHELLA: the blocked word is a clippable span, so textContent is the text and the chip is warn-toned", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "working", holder: "agent", blocked: true }),
    ]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    const chip = screen.getByTestId("header-waiting");
    expect(chip.querySelector(".kb-ibtn__word")?.textContent).toBe("1 blocked");
    expect(chip.querySelector(".kb-ibtn__badge")).toBeNull();
    expect(chip.textContent).toBe("1 blocked");
  });

  it("DKSHELLA: the waiting-only chip carries a hidden-from-AT count badge", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([row({ session_id: "a", state: "waiting" })]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    const badge = screen.getByTestId("header-waiting").querySelector(".kb-ibtn__badge")!;
    expect(badge.textContent).toBe("1");
    expect(badge.getAttribute("aria-hidden")).toBe("true");
  });

  it("OL IDEA1: with no blocked rows the chip is the plain waiting chip", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([row({ session_id: "a", state: "waiting" })]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    const chip = screen.getByTestId("header-waiting");
    expect(chip.className).toBe("kb-ibtn kb-ibtn--warn kb-ibtn--badge kb-waiting");
    expect(chip.hasAttribute("data-kb-blocked")).toBe(false);
  });
});

describe("WaitingChip — AH7 resuming rows", () => {
  const bg = { agent: 2, shell: 0, other: 0 };

  it("chip is hidden when every waiting row is resuming", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "waiting", background: bg }),
    ]);
    const { container } = renderChip();
    await waitFor(() => expect(fetchLiveStatus).toHaveBeenCalled());
    expect(container.firstChild).toBeNull();
  });

  it("chip count excludes resuming rows", async () => {
    vi.mocked(fetchLiveStatus).mockResolvedValueOnce([
      row({ session_id: "a", state: "waiting", background: bg }),
      row({ session_id: "b", state: "waiting" }),
      row({ session_id: "c", state: "waiting", background: { agent: 0, shell: 1, other: 0 } }),
    ]);
    renderChip();
    await waitFor(() => expect(screen.getByTestId("header-waiting")).toBeTruthy());
    expect(screen.getByTestId("header-waiting").textContent).toContain("2");
  });
});

describe("WaitingChip for a caller with terminals (ELSEWHERE)", () => {
  it("draws nothing, and still keeps the shared read going and the number in the tab title", async () => {
    id.admitted = true;
    resetAttentionForTest();
    vi.mocked(fetchLiveStatus).mockResolvedValue([
      row({ session_id: "a", state: "working", holder: "agent", blocked: true }),
      row({ session_id: "b", state: "waiting" }),
    ]);
    const { container, queryClient } = renderChip();
    await waitFor(() => expect(document.title).toMatch(/^\(1\)/));
    expect(container.innerHTML).toBe("");
    const observers = queryClient.getQueryCache().find({ queryKey: LIVE_SESSIONS_KEY })!.observers;
    expect(observers).toHaveLength(1);
    expect(observers[0].options.refetchInterval).toBe(10_000);
    resetAttentionForTest();
  });
});
