// @vitest-environment jsdom
//
// The browser view with a fake daemon behind `fetch` and a socket driven by hand.
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import type { TermBrowserInput } from "../../api/generated/TermBrowserInput";
import type { TermBrowserStatus } from "../../api/generated/TermBrowserStatus";
import { BrowserView } from "./BrowserView";
import { resetHoldsForTests } from "./session";
import { FakeWire, mkStatus } from "./testKit";
import { LOGIN_NOTE } from "./words";

const m = vi.hoisted(() => ({ phone: false }));
vi.mock("../../hooks/useIsMobile", () => ({ usePhonePanel: () => m.phone, useIsMobile: () => m.phone }));

const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const problem = (code: string, detail: string): Response => json(409, { type: `urn:kb:errors:terminal-${code}`, detail });

let now: TermBrowserStatus;
let posts: { op: string; body: unknown }[];
let refuse: Record<string, () => Response>;
let reloaded: boolean;
let wires: FakeWire[];
let sockets: string[];
let onClose: Mock<() => void>;
const wire = (): FakeWire => wires[wires.length - 1]!;
const LOGIN = { n: 1, address: "https://shop.example/login", login: true };
const PERSON = 1_760_000_000;
const field = (kind: "text" | "password" | "none"): TermBrowserStatus["field"] => ({ kind, choices: [], chosen: null });

beforeEach(() => {
  m.phone = false;
  resetHoldsForTests();
  now = mkStatus();
  posts = [];
  refuse = {};
  reloaded = true;
  wires = [];
  sockets = [];
  onClose = vi.fn<() => void>();
  vi.stubGlobal("createImageBitmap", async () => ({ width: 600, height: 450, close: () => {} }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: () => {} } as never);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(600);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(450);
  vi.stubGlobal(
    "WebSocket",
    class extends FakeWire {
      constructor(url: string) {
        super();
        sockets.push(url);
        wires.push(this);
      }
    },
  );
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: string | URL, init?: RequestInit) => {
      const { pathname } = new URL(String(input), "http://kb.test");
      const op = pathname.replace("/api/terms/t1/browser", "").replace("/", "");
      if (init?.method !== "POST") return json(200, now);
      posts.push({ op, body: init.body === undefined ? null : JSON.parse(String(init.body)) });
      const no = refuse[op];
      if (no !== undefined) return no();
      if (op === "ticket") return json(200, { ticket: "one-use", expires_in: 30, term: "t1" });
      if (op === "take") {
        now = { ...now, state: "person", field: field("none"), person_since_unix: PERSON };
        return json(200, { hold: "hold1", reloaded, status: now });
      }
      if (op === "give") {
        now = { ...now, state: "idle", field: null, person_since_unix: null };
        return json(200, { emptied: 1, status: now });
      }
      if (op === "input") {
        const body = JSON.parse(String(init.body)) as TermBrowserInput;
        return json(200, { seq: body.seq, done: body.events.length, status: now });
      }
      if (op === "keep") now = { ...now, logins: "kept", kept: true };
      return json(200, now);
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

async function open(status = now): Promise<void> {
  now = status;
  render(
    <QueryClientProvider client={new QueryClient()}>
      <BrowserView termId="t1" onClose={onClose} />
    </QueryClientProvider>,
  );
  await waitFor(() => expect(wires).toHaveLength(1));
  await act(async () => {
    wire().onopen?.();
    wire().state(now);
    if (now.page !== null) wire().picture({ page: now.page.n, w: 1200, h: 900 });
  });
}
const get = (id: string): HTMLElement => screen.getByTestId(id);
const input = (): HTMLInputElement => get("browser-field") as HTMLInputElement;
const typed = (v: string): void => void fireEvent.change(input(), { target: { value: v } });
const done = (): TermBrowserEvent[] => posts.filter((p) => p.op === "input").flatMap((p) => (p.body as TermBrowserInput).events);
const ops = (): string[] => posts.map((p) => p.op);
async function take(): Promise<void> {
  fireEvent.click(get("browser-take"));
  await waitFor(() => expect(get("browser-give")).toBeTruthy());
}
const tapAt = (x: number, y: number, pointerType = "mouse"): void => {
  const el = get("browser-stage");
  const at = { pointerId: 1, pointerType, button: 0, clientX: x, clientY: y };
  fireEvent.pointerDown(el, at);
  fireEvent.pointerUp(el, at);
};

describe("watching", () => {
  it("shows the page, its address as text and who drives, and nothing goes to the page", async () => {
    await open();
    expect(get("browser-who").textContent).toBe("The agent is using it.");
    const address = get("browser-address");
    expect(address.textContent).toBe("https://shop.example/login");
    expect(address.querySelector("a")).toBeNull();
    expect((get("browser-picture") as HTMLCanvasElement).hidden).toBe(false);
    expect(screen.queryByTestId("browser-field")).toBeNull();
    tapAt(10, 10);
    fireEvent.wheel(get("browser-stage"), { deltaY: 50 });
    expect(ops()).toEqual(["ticket"]);
    expect(sockets[0]).toContain("/api/terms/t1/browser/ws?ticket=one-use&w=600&h=450");
  });

  it("a picture of a page that is not shown any more is confirmed and not drawn", async () => {
    await open(mkStatus({ page: { n: 2, address: "https://a.example/", login: false } }));
    const bmp = vi.fn(async () => ({ width: 1, height: 1, close: () => {} }));
    vi.stubGlobal("createImageBitmap", bmp);
    await act(async () => wire().picture({ page: 1, frame: 9 }));
    await waitFor(() => expect(wire().sent).toContainEqual({ t: "got", frame: 9 }));
    expect(bmp).not.toHaveBeenCalled();
  });

  it("says what is missing where there is none", async () => {
    await open(mkStatus({ state: "none", page: null, setup: "old-terminal" }));
    expect(get("browser-view").textContent).toContain("This terminal was started before the browser was switched on. Restart it.");
    expect(screen.queryByTestId("browser-take")).toBeNull();
  });

  it("somebody else drives: it says so and offers to take over", async () => {
    await open(mkStatus({ state: "person", person_since_unix: PERSON }));
    expect(get("browser-who").textContent).toBe("You are using it in another place.");
    expect(get("browser-take")).toBeTruthy();
  });

  it("Esc closes the view, and gives nothing back", async () => {
    await open();
    fireEvent.keyDown(get("browser-view"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(ops()).toEqual(["ticket"]);
  });
});

describe("taking over", () => {
  it("log in: click, name, Tab, password, Enter, and give back", async () => {
    await open(mkStatus({ page: LOGIN }));
    await take();
    expect(posts.find((p) => p.op === "take")?.body).toEqual({ view: "v7k2m9qa" });
    expect(get("browser-who").textContent).toBe("You are using it. The agent waits.");
    expect(get("browser-login-note").textContent).toBe(LOGIN_NOTE);

    tapAt(300, 225);
    now = { ...now, field: field("text") };
    act(() => wire().state(now, { here: true }));
    await waitFor(() => expect(input().type).toBe("text"));
    expect(document.activeElement).toBe(input());
    typed("perché");
    fireEvent.keyDown(input(), { key: "Tab" });
    expect(input().value).toBe("");
    now = { ...now, field: field("password") };
    act(() => wire().state(now, { here: true }));
    expect(input().type).toBe("password");
    expect(input().getAttribute("autocomplete")).toBe("off");
    typed("made-up");
    fireEvent.keyDown(input(), { key: "Enter" });
    await waitFor(() => expect(done()).toHaveLength(5));
    expect(done()).toEqual([
      { kind: "tap", x: 32768, y: 32768 },
      { kind: "text", text: "perché" },
      { kind: "key", key: "tab" },
      { kind: "text", text: "made-up" },
      { kind: "key", key: "enter" },
    ]);

    fireEvent.click(get("browser-give"));
    await waitFor(() => expect(get("browser-take")).toBeTruthy());
    expect(posts.find((p) => p.op === "give")?.body).toEqual({ hold: "hold1" });
    expect(get("browser-who").textContent).toBe("The agent is not using it now.");
    expect(screen.queryByTestId("browser-field")).toBeNull();
    // Nothing of it stays in this browser.
    expect(JSON.stringify({ ...localStorage, ...sessionStorage })).not.toContain("made-up");
  });

  it("an accent that is put together goes when it is whole", async () => {
    await open();
    await take();
    fireEvent.compositionStart(input());
    typed("´");
    expect(done()).toEqual([]);
    typed("é");
    fireEvent.compositionEnd(input());
    await waitFor(() => expect(done()).toEqual([{ kind: "text", text: "é" }]));
  });

  it("what is being put together goes before a click does", async () => {
    await open();
    await take();
    fireEvent.compositionStart(input());
    typed("ciao");
    tapAt(300, 225);
    await waitFor(() => expect(done()).toEqual([{ kind: "text", text: "ciao" }, { kind: "tap", x: 32768, y: 32768 }]));
  });

  it("text that was typed under dots is never shown in letters", async () => {
    await open(mkStatus({ page: LOGIN }));
    await take();
    now = { ...now, field: field("password") };
    act(() => wire().state(now, { here: true }));
    typed("made-up");
    // The page shows the password: its field is a text field from now on.
    now = { ...now, field: field("text") };
    act(() => wire().state(now, { here: true }));
    expect(input().type).toBe("text");
    expect(input().value).toBe("");
  });

  it("Esc and Backspace go to the page, F6 to the buttons", async () => {
    await open();
    await take();
    fireEvent.keyDown(input(), { key: "Escape" });
    fireEvent.keyDown(input(), { key: "Backspace" });
    await waitFor(() => expect(done()).toEqual([{ kind: "key", key: "escape" }, { kind: "key", key: "backspace" }]));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(input(), { key: "F6" });
    expect(document.activeElement).toBe(get("browser-give"));
  });

  it("a list of the page is a list here", async () => {
    await open();
    await take();
    now = { ...now, field: { kind: "choice", choices: ["Italy", "<b>France</b>"], chosen: 0 } };
    act(() => wire().state(now, { here: true }));
    const list = get("browser-choice") as HTMLSelectElement;
    expect([...list.options].map((o) => o.textContent)).toEqual(["Italy", "<b>France</b>"]);
    fireEvent.change(list, { target: { value: "1" } });
    await waitFor(() => expect(done()).toEqual([{ kind: "choose", index: 1 }]));
  });

  it("a page that was not loaded anew can be, once", async () => {
    reloaded = false;
    await open();
    await take();
    fireEvent.click(get("browser-reload"));
    await waitFor(() => expect(done()).toEqual([{ kind: "key", key: "reload" }]));
    expect(screen.queryByTestId("browser-reload")).toBeNull();
  });

  it("a password that stays keeps the agent out, and says what to do", async () => {
    await open(mkStatus({ page: LOGIN }));
    await take();
    refuse.give = () => problem("browser-not-emptied", "A password is still in the page. Reload the page, then give back.");
    fireEvent.click(get("browser-give"));
    await waitFor(() => expect(get("browser-notice").textContent).toContain("A password is still in the page."));
    expect(get("browser-reload")).toBeTruthy();
    expect(get("browser-give")).toBeTruthy();
  });

  it("taken over in another place: the hold is over here", async () => {
    await open();
    await take();
    refuse.input = () => problem("browser-not-driving", "You are not driving any more. Press Take over.");
    now = { ...now, person_since_unix: PERSON + 60 };
    tapAt(10, 10);
    await waitFor(() => expect(get("browser-take")).toBeTruthy());
    expect(get("browser-notice").textContent).toBe("You are not driving any more. Press Take over.");
    expect(get("browser-who").textContent).toBe("You are using it in another place.");
  });

  it("closed and opened again on the same page, the person still drives", async () => {
    await open();
    await take();
    cleanup();
    expect(ops()).not.toContain("give");
    render(
      <QueryClientProvider client={new QueryClient()}>
        <BrowserView termId="t1" onClose={onClose} />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(wires).toHaveLength(2));
    await act(async () => {
      wire().onopen?.();
      wire().state(now, { view: "another1" });
    });
    expect(get("browser-give")).toBeTruthy();
    expect(get("browser-who").textContent).toBe("You are using it. The agent waits.");
  });

  it("remember: the logins stay for the project", async () => {
    await open();
    fireEvent.click(get("browser-logins"));
    fireEvent.click(get("browser-keep"));
    await waitFor(() => expect((get("browser-keep") as HTMLInputElement).checked).toBe(true));
    expect(posts.find((p) => p.op === "keep")?.body).toEqual({ keep: true });
  });
});

describe("the phone", () => {
  beforeEach(() => {
    m.phone = true;
  });

  it("a finger that moves scrolls the page; the keyboard opens only when it is asked", async () => {
    await open();
    await take();
    expect(document.activeElement).not.toBe(input());
    const el = get("browser-stage");
    const at = (y: number) => ({ pointerId: 1, pointerType: "touch", button: 0, clientX: 300, clientY: y });
    fireEvent.pointerDown(el, at(300));
    fireEvent.pointerMove(el, at(200));
    fireEvent.pointerUp(el, at(200));
    // One pixel here is two of the page.
    await waitFor(() => expect(done()).toEqual([{ kind: "wheel", x: 32768, y: 29127, dx: 0, dy: 200 }]));
  });

  it("two fingers zoom, and make no tap", async () => {
    await open();
    await take();
    const el = get("browser-stage");
    const at = (id: number, x: number) => ({ pointerId: id, pointerType: "touch", button: 0, clientX: x, clientY: 200 });
    fireEvent.pointerDown(el, at(1, 250));
    fireEvent.pointerDown(el, at(2, 350));
    fireEvent.pointerMove(el, at(2, 450));
    fireEvent.pointerUp(el, at(1, 250));
    fireEvent.pointerUp(el, at(2, 450));
    expect(parseFloat(get("browser-picture").style.width)).toBe(1200);
    expect(get("browser-zoom").getAttribute("aria-label")).toBe("Whole page");
    expect(done()).toEqual([]);
  });

  it("has the keys that its keyboard does not", async () => {
    await open();
    await take();
    typed("ab");
    fireEvent.click(get("browser-key-backspace"));
    fireEvent.click(get("browser-key-enter"));
    await waitFor(() => expect(done()).toEqual([{ kind: "text", text: "ab" }, { kind: "key", key: "backspace" }, { kind: "key", key: "enter" }]));
  });
});
