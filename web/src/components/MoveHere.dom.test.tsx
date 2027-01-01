// @vitest-environment jsdom
//
// "Move here": what the page shows for each state, for both tools, on a computer and on a phone, and what it sends.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { setMoveIn } from "../api/terms";
import type { TermMove } from "../api/generated/TermMove";
import { keepScope, resetScopeForTest } from "../terminal/hub/scopeHere";
import ConfirmProvider from "./ConfirmProvider";
import { MoveHere } from "./MoveHere";

const SID = "11111111-2222-4333-8444-555555555555";
const said: string[] = [];
vi.mock("../lib/toast", () => ({ toast: { ok: (m: string) => said.push(m), err: vi.fn(), info: vi.fn() } }));

/** What the daemon answers to a look, and what was sent to it. */
let now: TermMove;
let pressed: unknown[];
let onPress: () => Response;
let onGroups: (url: string, init?: RequestInit) => Response;

const json = (v: unknown, status = 200): Response =>
  new Response(JSON.stringify(v), { status, headers: { "Content-Type": "application/json" } });

function Where() {
  return <p data-testid="where">{useLocation().pathname}</p>;
}

const ui = (harness: string, o: { outside?: boolean; open?: boolean } = {}) => (
  <MoveHere sid={SID} harness={harness} outside={o.outside ?? true} open={o.open ?? false}>
    <p data-testid="today">Go on with it where it runs.</p>
  </MoveHere>
);

function mount(harness: string, o?: { outside?: boolean; open?: boolean }) {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const all = (node: React.ReactNode) => (
    <QueryClientProvider client={qc}>
      <ConfirmProvider>
        <MemoryRouter initialEntries={["/sessions/s"]}>
          <Routes>
            <Route path="/sessions/s" element={node} />
            <Route path="*" element={<Where />} />
          </Routes>
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>
  );
  const view = render(all(ui(harness, o)));
  return { ...view, turn: (next: { outside?: boolean; open?: boolean }) => view.rerender(all(ui(harness, next))) };
}

/** Let the reads and the timers up to `ms` happen. */
const pass = (ms = 0) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
    // A read, its body and the word to the page are a few turns.
    for (let i = 0; i < 6; i++) await vi.advanceTimersByTimeAsync(1);
  });
const button = () => screen.queryByTestId("move-here");

beforeEach(() => {
  vi.useFakeTimers();
  said.length = 0;
  pressed = [];
  now = { state: "ready", seen: "m1" };
  onPress = () => {
    now = { state: "moving", no: 7 };
    return json(now, 202);
  };
  onGroups = () => json({}, 404);
  resetScopeForTest();
  setMoveIn(true);
  HTMLDialogElement.prototype.showModal = function showModal() {
    this.setAttribute("open", "");
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: unknown, init?: RequestInit) => {
      if (String(url).includes("/api/groups")) return onGroups(String(url), init);
      expect(String(url)).toContain(`/api/terms/move/${SID}`);
      if (init?.method !== "POST") return json(now);
      pressed.push(JSON.parse(String(init.body)));
      return onPress();
    }),
  );
});
afterEach(() => {
  cleanup();
  setMoveIn(false);
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const phone = () =>
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: q.includes("max-width"),
    media: q,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
  }));

describe.each([
  ["claude", "computer"],
  ["claude", "phone"],
  ["omp", "computer"],
  ["omp", "phone"],
])("a %s session on a %s", (harness, width) => {
  beforeEach(() => {
    if (width === "phone") phone();
  });

  it("idle: asks once, moves it and opens its terminal", async () => {
    mount(harness);
    await pass();
    expect(button()!.textContent).toBe("Move here");
    expect(screen.queryByTestId("today")).toBeNull();
    fireEvent.click(button()!);
    await pass();
    expect(screen.getAllByText("Move this session here?").length).toBeGreaterThan(0);
    expect(document.body.textContent).toContain("It stops in the other window and goes on here. Programs it started stop too.");
    const lost = document.body.textContent!.includes("Text you typed there and did not send will be lost.");
    expect(lost).toBe(harness === "claude");
    expect(pressed).toEqual([]);
    fireEvent.click(document.querySelector(".confirm__go")!);
    await pass();
    expect(pressed).toEqual([{ seen: "m1" }]);
    expect(button()!.textContent).toBe("Moving…");
    // A second press while it moves is nothing.
    fireEvent.click(button()!);
    await pass();
    expect(pressed).toHaveLength(1);
    now = { state: "no", last: { no: 7, end: "moved", term: "t9" } };
    await pass(1_000);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t9");
    expect(said).toEqual(["Moved. You can close the other window."]);
  });

  it("no: stops nothing", async () => {
    mount(harness);
    await pass();
    fireEvent.click(button()!);
    await pass();
    fireEvent.click(document.querySelector(".confirm__cancel")!);
    await pass();
    expect(pressed).toEqual([]);
    expect(button()!.textContent).toBe("Move here");
  });

  it("busy: says so, and the button comes by itself", async () => {
    now = { state: "busy" };
    mount(harness);
    await pass();
    expect(screen.getByTestId("move-busy").textContent).toBe("Busy there. You can move it when it is done.");
    expect(button()).toBeNull();
    now = { state: "ready", seen: "m2" };
    await pass(10_000);
    expect(button()).not.toBeNull();
    expect(screen.queryByTestId("move-busy")).toBeNull();
  });

  it("not known: what the page says today", async () => {
    now = { state: "no", why: "not_sure" };
    mount(harness);
    await pass();
    expect(screen.getByTestId("today")).toBeTruthy();
    expect(button()).toBeNull();
  });
});

describe("a move that did not end in a terminal", () => {
  const go = async (last: TermMove["last"]) => {
    const view = mount("claude");
    await pass();
    fireEvent.click(button()!);
    await pass();
    fireEvent.click(document.querySelector(".confirm__go")!);
    await pass();
    now = { state: "no", last };
    await pass(1_000);
    return view;
  };

  it.each([
    [{ no: 7, end: "nothing", why: "in_use" }, "Nothing was stopped. It is in use there."],
    [{ no: 7, end: "nothing", why: "not_found" }, "Nothing was stopped. kb cannot find it."],
    [{ no: 7, end: "nothing", why: "no_room" }, "Nothing was stopped. There is no room for one more terminal."],
    [{ no: 7, end: "nothing", why: "no_folder" }, "Nothing was stopped. Its folder is gone."],
    [{ no: 7, end: "nothing", why: "not_saved" }, "Nothing was stopped. The conversation there is not saved."],
    [{ no: 7, end: "still_there" }, "It has not stopped yet. Look at the other window."],
    // kb was started again meanwhile and knows nothing of this move.
    [undefined, "kb does not know if it stopped. Look at the other window."],
    [{ no: 6, end: "moved", term: "t1" }, "kb does not know if it stopped. Look at the other window."],
  ] as const)("%o", async (last, words) => {
    await go(last);
    expect(screen.getByTestId("move-said").textContent).toBe(words);
    expect(screen.queryByTestId("where")).toBeNull();
    expect(said).toEqual([]);
  });

  it("it stopped there: the page keeps saying it while its row is over, with Go on", async () => {
    const view = await go({ no: 7, end: "stopped" });
    view.turn({ outside: false });
    await pass();
    expect(screen.getByTestId("move-said").textContent).toBe("It stopped there. Press Go on.");
    expect(screen.getByTestId("continue-in-terminal").getAttribute("href")).toBe(`/terminals?launch=1&resume=${SID}`);
    // It runs here now.
    view.turn({ outside: false, open: true });
    await pass();
    expect(screen.queryByTestId("move-said")).toBeNull();
    expect(screen.getByTestId("today")).toBeTruthy();
  });

  it("Moving stays while the session is over there and not here yet", async () => {
    const view = mount("omp");
    await pass();
    fireEvent.click(button()!);
    await pass();
    fireEvent.click(document.querySelector(".confirm__go")!);
    await pass();
    view.turn({ outside: false });
    await pass(1_000);
    expect(button()!.textContent).toBe("Moving…");
    expect(screen.queryByTestId("today")).toBeNull();
  });
});

describe("a press", () => {
  it("looks again first: it works by now", async () => {
    mount("claude");
    await pass();
    now = { state: "busy" };
    fireEvent.click(button()!);
    await pass();
    expect(document.querySelector(".confirm__go")).toBeNull();
    expect(screen.getByTestId("move-said").textContent).toBe("Nothing was stopped. It is in use there.");
    expect(pressed).toEqual([]);
  });

  it("the look before the question gets no answer: nothing was sent, so nothing was stopped", async () => {
    mount("omp");
    await pass();
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        throw new TypeError("network");
      }),
    );
    fireEvent.click(button()!);
    await pass();
    expect(document.querySelector(".confirm__go")).toBeNull();
    expect(screen.getByTestId("move-said").textContent).toBe("Nothing was stopped. kb could not check it safely.");
  });

  it("the daemon refuses: nothing was stopped; it does not answer: not known", async () => {
    for (const [answer, words] of [
      [() => json({ title: "Forbidden" }, 403), "Nothing was stopped. kb could not check it safely."],
      [
        () => {
          throw new TypeError("network");
        },
        "kb does not know if it stopped. Look at the other window.",
      ],
    ] as const) {
      onPress = answer;
      mount("claude");
      await pass();
      fireEvent.click(button()!);
      await pass();
      fireEvent.click(document.querySelector(".confirm__go")!);
      await pass();
      expect(screen.getByTestId("move-said").textContent).toBe(words);
      cleanup();
    }
  });
});

it("where it is off, for another tool, and inside a terminal, nothing changes and nothing is asked", async () => {
  mount("codex");
  await pass();
  expect(screen.getByTestId("today")).toBeTruthy();
  cleanup();
  mount("claude", { outside: false });
  await pass();
  expect(screen.getByTestId("today")).toBeTruthy();
  cleanup();
  setMoveIn(false);
  mount("claude");
  await pass();
  expect(screen.getByTestId("today")).toBeTruthy();
  expect(button()).toBeNull();
  expect(fetch).not.toHaveBeenCalled();
});

it("a move that runs when the page is loaded is shown, and opens nothing by itself", async () => {
  now = { state: "moving", no: 3 };
  mount("omp");
  await pass();
  expect(button()!.textContent).toBe("Moving…");
  now = { state: "no", last: { no: 3, end: "moved", term: "t9" } };
  await pass(1_000);
  expect(screen.queryByTestId("where")).toBeNull();
  expect(said).toEqual([]);
});

describe("from a window of one named group", () => {
  const G = "g_0123456789ab";
  let placed: unknown[];
  /** Where the session stands, as the daemon says it; null: nowhere yet. */
  let place: object | null | "failed";
  beforeEach(() => {
    placed = [];
    keepScope("/terminals", `?group=${G}`);
    onGroups = (url, init) => {
      if (init?.method === "POST") {
        placed.push(JSON.parse(String(init.body)));
        return json({ rev: 2 });
      }
      if (url.includes("session=")) return place === "failed" ? json({}, 502) : json({ rev: 1, groups: [], ...(place === null ? {} : { of_session: place }) });
      return json({ rev: 1, groups: [{ id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: true, heading: true }] });
    };
  });
  afterEach(() => resetScopeForTest());

  const move = async (): Promise<string> => {
    mount("claude");
    await pass();
    fireEvent.click(button()!);
    await pass();
    const asked = document.body.textContent!;
    fireEvent.click(document.querySelector(".confirm__go")!);
    await pass();
    now = { state: "no", last: { no: 7, end: "moved", term: "t9" } };
    await pass(1_000);
    await pass();
    return asked;
  };

  it("a session that never had a place joins it, and the question says so", async () => {
    place = null;
    expect(await move()).toContain("It joins the group Fonts.");
    expect(placed).toEqual([{ session: SID, group: G }]);
  });

  it.each([
    ["in another group", { group: "g_ba9876543210", name: "Corpora", by: "you", at_unix: 1 }],
    ["by project, chosen by him", { group: null, by: "you", at_unix: 1 }],
    ["not known, because the read failed", "failed" as const],
  ])("one %s keeps its place", async (_what, at) => {
    place = at;
    expect(await move()).not.toContain("It joins");
    expect(placed).toEqual([]);
    expect(screen.getByTestId("where").textContent).toBe("/terminals/t9");
  });
});
