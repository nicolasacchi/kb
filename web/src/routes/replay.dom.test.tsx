// @vitest-environment jsdom
//
// The replay page in the hand: the beat under the playhead is readable in full, the rail is one Tab stop, and a
// failed read offers another try.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import ReplayRoute from "./replay";

const SID = "abcdef0123456789";

function beat(seq: number, kind: string, detail: string, extra: Record<string, unknown> = {}) {
  return { beat: { seq, ts_unix: 1_700_000_000 + seq, delta_secs: seq, kind, detail, count: 1, ...extra } };
}

const REPLAY = {
  grammar: "session-replay/1",
  session_id: SID,
  kb: "mem",
  artifact_id: "art",
  beats: [
    beat(0, "prompt", "fix the widget"),
    beat(1, "bash", "cargo test -p widget", { turn: "t-0a1b2c3d4e5f" }),
    beat(2, "assistant", "The **widget** is `fixed`"),
    beat(3, "read", "hosts", { path: "/etc/hosts" }),
  ],
  started_at: 1_700_000_000,
  ended_at: 1_700_000_003,
  duration_secs: 3,
  records: 4,
  metadata_skipped: 0,
  out_of_order: 0,
  collapsed: 0,
  truncated: false,
  dropped: 0,
  total_beats: 4,
  matched: 4,
  window: {},
  scrubbed: false,
  redactions: 0,
};

let answer: () => Response;
const had = Object.getOwnPropertyDescriptor(Element.prototype, "scrollIntoView");

beforeEach(() => {
  answer = () => new Response(JSON.stringify(REPLAY), { status: 200, headers: { "Content-Type": "application/json" } });
  Element.prototype.scrollIntoView = () => {};
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown) =>
      String(url).includes("/replay") ? answer() : new Response("{}", { status: 200, headers: { "Content-Type": "application/json" } }),
    ),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  if (had) Object.defineProperty(Element.prototype, "scrollIntoView", had);
  else delete (Element.prototype as { scrollIntoView?: unknown }).scrollIntoView;
});

function mount() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={[`/replay/mem/${SID}`]}>
        <Routes>
          <Route path="/replay/:kb/:sid" element={<ReplayRoute />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const beats = () => [...screen.getByTestId("replay-rail").querySelectorAll<HTMLElement>("[data-beat-index]")];

describe("ReplayRoute", () => {
  it("shows the current beat in the stage, with its turn in the transcript", async () => {
    mount();
    expect((await screen.findByTestId("replay-current-beat")).textContent).toContain("fix the widget");
    expect(screen.queryByTestId("replay-turn-link")).toBeNull();
    fireEvent.click(beats()[1]);
    await waitFor(() => expect(screen.getByTestId("replay-current-beat").textContent).toContain("cargo test -p widget"));
    expect(screen.getByTestId("replay-turn-link").getAttribute("href")).toBe(`/sessions/${SID}#t-0a1b2c3d4e5f`);
    // No beat of this session names a document of a corpus: the page is laid out for text.
    expect(screen.getByTestId("replay-view").getAttribute("data-stage")).toBe("text");
  });

  it("prints the agent's words without their Markdown marks, and all of a cut row in its title", async () => {
    mount();
    await screen.findByTestId("replay-rail");
    const detail = beats()[2].querySelector(".kb-replay__detail") as HTMLElement;
    expect(detail.textContent).toBe("The widget is fixed");
    expect(detail.title).toBe("The widget is fixed");
  });

  it("the rail is one Tab stop; Up and Down step the playhead and focus goes with it", async () => {
    mount();
    await screen.findByTestId("replay-rail");
    expect(beats().map((b) => b.tabIndex)).toEqual([0, -1, -1, -1]);
    beats()[0].focus();
    fireEvent.keyDown(beats()[0], { key: "ArrowDown" });
    await waitFor(() => expect(document.activeElement).toBe(beats()[1]));
    expect(beats().map((b) => b.tabIndex)).toEqual([-1, 0, -1, -1]);
    fireEvent.keyDown(beats()[1], { key: "ArrowUp" });
    await waitFor(() => expect(document.activeElement).toBe(beats()[0]));
  });

  it("Down outside the rail is left to the page", async () => {
    mount();
    await screen.findByTestId("replay-rail");
    // fireEvent returns false when the default action was prevented.
    expect(fireEvent.keyDown(document.body, { key: "ArrowDown" })).toBe(true);
    expect(beats()[0].getAttribute("aria-current")).toBe("true");
  });

  it("a failed read says so and can be tried again", async () => {
    answer = () => new Response("{}", { status: 500 });
    mount();
    const again = await screen.findByRole("button", { name: "Try again" });
    answer = () => new Response(JSON.stringify(REPLAY), { status: 200, headers: { "Content-Type": "application/json" } });
    fireEvent.click(again);
    await screen.findByTestId("replay-rail");
  });
});
