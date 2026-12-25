// @vitest-environment jsdom
//
// One message to several terminals, through the real Terminals page with mocked data hooks and a fake daemon.
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import type { TermRow } from "../../api/terms";

const m = vi.hoisted(() => ({ terms: { terms: [] as unknown[], isLoading: false, isError: false } }));
vi.mock("../../components/ConfirmProvider", () => ({
  useConfirm: () => async () => false,
  useConfirmOptional: () => async () => false,
}));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../useTerms", () => ({ useTerms: () => m.terms }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));
vi.mock("../../hooks/useNowTick", () => ({ useNowTick: () => 1_000_000_000_000 }));
vi.mock("../peek", () => ({
  usePeekTrigger: () => ({ onPointerEnter: () => {}, onPointerLeave: () => {}, onFocus: () => {}, onBlur: () => {} }),
}));
vi.mock("../prefetchPanel", () => ({ prefetchTerminalPanel: () => {} }));
vi.mock("../ticketStash", () => ({ premintTicket: () => {} }));

import TerminalsPageRoute from "../../routes/terminalsPage";
import { mkTerm } from "../hub/switchTestKit";
import { ENTER_LIMIT_MS } from "../inputLine";
import { lineFact } from "../phone/lineFact";
import { AT_ONCE, __resetMany } from "./manyStore";

type Reply = () => Response | Promise<Response>;
interface Paste {
  id: string;
  body: unknown;
}
let pastes: Paste[];
/** The next answers of a terminal's paste route; with none left it takes the message. */
let replies: Record<string, Reply[]>;

const json = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const taken: Reply = () => json(200, { entered: true });
const refusal =
  (type: string): Reply =>
  () =>
    json(409, { type: `urn:kb:errors:${type}`, title: "Conflict", detail: "nothing was written" });

const list = (...terms: TermRow[]): void => {
  m.terms = { terms, isLoading: false, isError: false };
};
const mount = () =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <MemoryRouter initialEntries={["/terminals"]}>
        <TerminalsPageRoute />
      </MemoryRouter>
    </QueryClientProvider>,
  );
const item = (id: string): HTMLElement => document.querySelector(`[data-testid="hub-item"][data-term="${id}"]`) as HTMLElement;
const box = (id: string): HTMLInputElement => within(item(id)).getByTestId("many-check") as HTMLInputElement;
const note = (id: string): string | null => within(item(id)).queryByTestId("many-note")?.textContent ?? null;
const text = (): HTMLTextAreaElement => screen.getByTestId("many-text") as HTMLTextAreaElement;
const send = (): HTMLElement => screen.getByTestId("many-send");
const said = (): string | null => screen.getByTestId("many-said").textContent;
const open = (): void => {
  fireEvent.click(screen.getByTestId("many-open"));
};
const write = (value: string): void => {
  fireEvent.change(text(), { target: { value } });
};
const sentTo = (): string[] => pastes.map((p) => p.id);

beforeAll(() => {
  if (!HTMLDialogElement.prototype.showModal) {
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      this.open = true;
    };
  }
});
beforeEach(() => {
  localStorage.clear();
  __resetMany();
  for (const id of ["a", "held"]) lineFact.clear(id);
  pastes = [];
  replies = {};
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const paste = /^\/api\/terms\/([^/]+)\/paste$/.exec(String(input));
      if (paste === null) return json(200, { terms: [], sessions: [] });
      const id = paste[1];
      pastes.push({ id, body: JSON.parse(String(init?.body)) });
      return (replies[id]?.shift() ?? taken)();
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the choice", () => {
  it("offers a box for every agent's terminal that runs, one that asks or works too; none for a shell or an ended one", () => {
    list(
      mkTerm("idle"),
      mkTerm("works", { harness: "omp", state: "working" }),
      mkTerm("asks", { blocked: true }),
      mkTerm("shell", { harness: "shell" }),
      mkTerm("dead", { pane_dead: true }),
      mkTerm("stale", { stale: true }),
    );
    mount();
    expect(screen.queryByTestId("many-check")).toBeNull();
    open();
    const ids = screen.getAllByTestId("many-check").map((b) => b.closest("li")?.getAttribute("data-term"));
    expect(ids.sort()).toEqual(["asks", "idle", "works"]);
    // What the message will meet there is said once a terminal is chosen.
    expect(note("works")).toBeNull();
    for (const id of ["idle", "works", "asks"]) fireEvent.click(box(id));
    expect(note("works")).toMatch(/^omp is working\. .*running turn/);
    expect(note("asks")).toMatch(/It asks something now/);
    expect(note("idle")).toBeNull();
  });

  it("the header of a project chooses all of it and nothing else", () => {
    list(mkTerm("a1", { cwd: "/w/alpha" }), mkTerm("a2", { cwd: "/w/alpha" }), mkTerm("b1", { cwd: "/w/beta" }));
    mount();
    open();
    fireEvent.click(box("a1"));
    const all = screen.getByRole("checkbox", { name: "All of this project, alpha" }) as HTMLInputElement;
    expect([all.checked, all.indeterminate]).toEqual([false, true]);
    fireEvent.click(all);
    expect([box("a1").checked, box("a2").checked, box("b1").checked]).toEqual([true, true, false]);
    expect([all.checked, all.indeterminate]).toEqual([true, false]);
    fireEvent.click(all);
    expect(screen.getByTestId("many-count").textContent).toMatch(/^Choose/);
  });

  it("Escape in the field leaves the page as it was before, with the focus on the button, and keeps the text", () => {
    list(mkTerm("a"), mkTerm("b", { state: "working" }));
    mount();
    const page = screen.getByTestId("hub-page");
    const before = page.innerHTML;
    open();
    fireEvent.click(box("b"));
    write("use the CI");
    expect(page.innerHTML).not.toBe(before);
    fireEvent.keyDown(text(), { key: "Escape" });
    expect(page.innerHTML).toBe(before);
    expect(document.activeElement).toBe(screen.getByTestId("many-open"));
    open();
    expect(text().value).toBe("use the CI");
    expect(box("b").checked).toBe(false);
    expect(pastes).toEqual([]);
  });
});

describe("sending", () => {
  it("Enter sends the text once to each chosen terminal, and only while it is free; then the field is empty", async () => {
    list(mkTerm("a"), mkTerm("b", { harness: "omp" }), mkTerm("c"));
    mount();
    open();
    write("start it\nin parallel");
    fireEvent.keyDown(text(), { key: "Enter" });
    expect(pastes).toEqual([]);
    fireEvent.click(box("a"));
    fireEvent.click(box("b"));
    fireEvent.keyDown(text(), { key: "Enter", shiftKey: true });
    fireEvent.keyDown(text(), { key: "Enter", isComposing: true });
    expect(pastes).toEqual([]);
    fireEvent.keyDown(text(), { key: "Enter" });
    fireEvent.keyDown(text(), { key: "Enter" });
    expect(screen.queryByTestId("many-compare")).toBeNull();
    await waitFor(() => expect(said()).toBe("Sent to 2."));
    // The way to the answers, until the next message is written.
    expect(screen.getByRole("link", { name: "Compare answers" }).getAttribute("href")).toBe("/terminals/_compare?t=a,b");
    const body = { text: "start it\nin parallel", enter: true, if_free: true };
    expect(pastes.sort((x, y) => x.id.localeCompare(y.id))).toEqual([
      { id: "a", body },
      { id: "b", body },
    ]);
    expect(note("a")).toBe("Sent.");
    expect(note("c")).toBeNull();
    expect(text().value).toBe("");
    write("the next one");
    expect(screen.queryByTestId("many-compare")).toBeNull();
  });

  it("one that asks and one with a held line are refused in words, and only they are tried again", async () => {
    list(mkTerm("free"), mkTerm("asks"), mkTerm("typed"), mkTerm("held"));
    replies = { asks: [refusal("term-blocked")], typed: [refusal("term-just-typed")] };
    mount();
    lineFact.feed("held", { kind: "paste" });
    open();
    for (const id of ["free", "asks", "typed", "held"]) fireEvent.click(box(id));
    write("go on");
    fireEvent.click(send());
    await waitFor(() => expect(said()).toBe("Sent to 1. 3 not sent."));
    // One answer is nothing to compare.
    expect(screen.queryByTestId("many-compare")).toBeNull();
    // The line this page itself left a text in is not even asked for.
    expect(sentTo().sort()).toEqual(["asks", "free", "typed"]);
    expect(note("asks")).toMatch(/^Not sent\. It asks something/);
    expect(note("typed")).toMatch(/^Not sent\. Somebody typed there/);
    expect(note("held")).toMatch(/^Not sent\. A text you put in its input line/);
    expect(text().value).toBe("go on");
    expect(box("free").checked).toBe(false);

    lineFact.clear("held");
    pastes = [];
    // A held Enter does not try again by itself.
    fireEvent.keyDown(text(), { key: "Enter", repeat: true });
    expect(pastes).toEqual([]);
    expect(send().textContent).toBe("Try again (3)");
    fireEvent.click(send());
    await waitFor(() => expect(said()).toBe("Sent to 4."));
    expect(sentTo().sort()).toEqual(["asks", "held", "typed"]);
    expect(text().value).toBe("");
  });

  it("no answer in time is not known: it is not sent again, by the header of its project neither", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    list(mkTerm("slow", { cwd: "/w/p" }), mkTerm("asks", { cwd: "/w/p" }));
    replies = { slow: [() => new Promise<Response>(() => {})], asks: [refusal("term-blocked")] };
    mount();
    open();
    fireEvent.click(screen.getByTestId("many-all"));
    write("go on");
    fireEvent.click(send());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(ENTER_LIMIT_MS);
    });
    expect(said()).toBe("Sent to 0. 1 not sent. 1 not known.");
    expect(note("slow")).toMatch(/^Not known whether it arrived\./);
    fireEvent.click(screen.getByTestId("many-all"));
    fireEvent.click(screen.getByTestId("many-all"));
    expect([box("slow").checked, box("asks").checked]).toEqual([false, true]);
    vi.useRealTimers();
    fireEvent.click(send());
    // Not everybody has it for certain: the text stays.
    await waitFor(() => expect(said()).toBe("Sent to 1. 1 not known."));
    expect(sentTo().filter((id) => id === "slow")).toHaveLength(1);
    expect(text().value).toBe("go on");
  });

  it("a text that is written but not entered is not written a second time", async () => {
    list(mkTerm("a"));
    replies = {
      a: [() => json(200, { entered: false, enter_error: { status: 409, type: "urn:kb:errors:term-blocked", detail: "x" } })],
    };
    mount();
    open();
    fireEvent.click(box("a"));
    write("go on");
    fireEvent.click(send());
    await waitFor(() => expect(said()).toBe("Sent to 0. 1 written but not sent."));
    expect(note("a")).toMatch(/^Written in its input line, but not sent\./);
    expect(box("a").checked).toBe(false);
  });

  it("writes to three terminals at a time", async () => {
    const ids = ["a", "b", "c", "d", "e"];
    list(...ids.map((id) => mkTerm(id)));
    const waiting: Array<() => void> = [];
    replies = Object.fromEntries(
      ids.map((id) => [id, [() => new Promise<Response>((resolve) => waiting.push(() => resolve(json(200, { entered: true }))))]]),
    );
    mount();
    open();
    for (const id of ids) fireEvent.click(box(id));
    write("go on");
    fireEvent.click(send());
    await waitFor(() => expect(pastes).toHaveLength(AT_ONCE));
    await act(async () => {});
    expect(pastes).toHaveLength(3);
    act(() => waiting[0]());
    await waitFor(() => expect(pastes).toHaveLength(4));
    act(() => waiting[1]());
    await waitFor(() => expect(pastes).toHaveLength(5));
    act(() => waiting.slice(2).forEach((go) => go()));
    await waitFor(() => expect(said()).toBe("Sent to 5."));
    expect(new Set(sentTo()).size).toBe(5);
  });

  it("a command that opens a menu goes to nobody, and the page says why", async () => {
    list(mkTerm("a"), mkTerm("b", { harness: "omp" }));
    mount();
    open();
    fireEvent.click(box("a"));
    fireEvent.click(box("b"));
    write("/model");
    fireEvent.click(send());
    expect(said()).toMatch(/\/model may open a menu/);
    expect(pastes).toEqual([]);
    expect(box("a").checked).toBe(true);
    write("/compact");
    expect(said()).toBe("");
    fireEvent.click(send());
    await waitFor(() => expect(said()).toBe("Sent to 2."));
  });

  it("whoever leaves the page while it sends finds on the way back who took it", async () => {
    list(mkTerm("a"), mkTerm("b"));
    let answer = (): void => {};
    replies = {
      a: [() => new Promise<Response>((resolve) => (answer = () => resolve(json(200, { entered: true }))))],
      b: [refusal("term-blocked")],
    };
    const { unmount } = mount();
    open();
    fireEvent.click(box("a"));
    fireEvent.click(box("b"));
    write("go on");
    fireEvent.click(send());
    await waitFor(() => expect(note("b")).toMatch(/^Not sent/));
    // Its results would be lost: the choice cannot be left now.
    fireEvent.click(screen.getByTestId("many-cancel"));
    expect(screen.getByTestId("many-bar")).toBeTruthy();
    unmount();
    answer();
    mount();
    await waitFor(() => expect(said()).toBe("Sent to 1. 1 not sent."));
    expect(note("a")).toBe("Sent.");
    expect(sentTo()).toEqual(["a", "b"]);
  });
});

describe("on a phone", () => {
  it("starts in the More sheet; Enter is a new line, as in the phone's composer", async () => {
    vi.stubGlobal("matchMedia", (q: string) => ({
      matches: true,
      media: q,
      addEventListener() {},
      removeEventListener() {},
      addListener() {},
      removeListener() {},
    }));
    list(mkTerm("a"));
    mount();
    expect(screen.queryByTestId("many-open")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-menu"));
    open();
    await screen.findByTestId("many-bar");
    // The New session button makes room.
    expect(screen.getByTestId("hub-new").hidden).toBe(true);
    fireEvent.click(box("a"));
    write("go on");
    expect(fireEvent.keyDown(text(), { key: "Enter" })).toBe(true);
    expect(pastes).toEqual([]);
    fireEvent.click(send());
    await waitFor(() => expect(said()).toBe("Sent to 1."));
  });
});
