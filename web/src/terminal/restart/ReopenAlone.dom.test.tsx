// @vitest-environment jsdom
//
// The switch, and what it does: a page he looks at asks once, any other asks nothing.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TermRestart } from "../../api/generated/TermRestart";
import { setRestartRev } from "../../api/terms";
import { AloneSetting, AloneSwitch } from "./AloneSwitch";
import { ReopenAlone } from "./ReopenAlone";
import { mkAt, mkRound, mkSaid } from "./restartTestKit";

let said: TermRestart;
let status: number;
let pressStatus: number;
let sent: { method: string; path: string; body: Record<string, unknown> }[];
let focused: boolean;
let visible: DocumentVisibilityState;

const mount = (children: React.ReactNode) => render(<QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>);
const rest = () => act(async () => new Promise<void>((done) => setTimeout(done, 20)));

beforeEach(() => {
  said = mkSaid(mkRound([mkAt("a")]), { auto: true, alone: true });
  status = 200;
  pressStatus = 200;
  sent = [];
  focused = true;
  visible = "visible";
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visible);
  setRestartRev(1);
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input).split("/api/terms/restart")[1];
      if (path === undefined) return new Response("{}", { status: 404 });
      const method = init?.method ?? "GET";
      if (method !== "GET") sent.push({ method, path, body: JSON.parse(String(init?.body)) });
      if (method !== "GET" && pressStatus !== 200) return new Response("{}", { status: pressStatus });
      if (path === "/auto") said = { ...said, rev: said.rev + 1, auto: sent.at(-1)?.body.on === true };
      if (path === "/reopen") said = { ...said, rev: said.rev + 1, alone: false };
      return new Response(JSON.stringify(said), { status });
    }),
  );
});
afterEach(() => {
  cleanup();
  setRestartRev(undefined);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("ReopenAlone", () => {
  it("asks once when he looks at the page, and says that it was not a press", async () => {
    mount(<ReopenAlone />);
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ method: "POST", path: "/reopen", body: { auto: true } });
    expect(sent[0].body.ids).toBeUndefined();
    fireEvent.focus(window);
    await rest();
    expect(sent).toHaveLength(1);
  });

  it("a tab in the background and a window without the focus ask nothing until he comes to them", async () => {
    focused = false;
    visible = "hidden";
    mount(<ReopenAlone />);
    await rest();
    visible = "visible";
    fireEvent(document, new Event("visibilitychange"));
    await rest();
    expect(sent).toEqual([]);
    focused = true;
    fireEvent.focus(window);
    await waitFor(() => expect(sent).toHaveLength(1));
  });

  it("asks nothing with the switch off, or when it has begun once", async () => {
    said = { ...said, auto: false, alone: false };
    mount(<ReopenAlone />);
    await rest();
    fireEvent.focus(window);
    await rest();
    expect(sent).toEqual([]);
  });

  it("does not try again and again when it fails", async () => {
    pressStatus = 502;
    mount(<ReopenAlone />);
    await waitFor(() => expect(sent).toHaveLength(1));
    fireEvent.focus(window);
    await rest();
    expect(sent).toHaveLength(1);
  });
});

describe("the switch", () => {
  const box = () => screen.findByTestId<HTMLInputElement>("restart-alone");

  it("is off at first and says what it does; a press is kept by the daemon", async () => {
    said = mkSaid(mkRound([mkAt("a")]));
    mount(<AloneSwitch />);
    expect((await box()).checked).toBe(false);
    expect(document.body.textContent).toContain("never when the machine starts");
    fireEvent.click(await box());
    await waitFor(() => expect(sent).toEqual([{ method: "PUT", path: "/auto", body: { on: true } }]));
    await waitFor(async () => expect((await box()).checked).toBe(true));
  });

  it("stands in Settings also when there is nothing to reopen, and goes back when it was not saved", async () => {
    setRestartRev(null);
    said = mkSaid(undefined);
    mount(<AloneSetting />);
    await box();
    pressStatus = 500;
    fireEvent.click(await box());
    expect((await screen.findByRole("alert")).textContent).toContain("This was not saved");
    expect((await box()).checked).toBe(false);
  });

  it("is not there with an older daemon", async () => {
    status = 404;
    mount(<AloneSetting />);
    await rest();
    expect(screen.queryByTestId("settings-restart")).toBeNull();
  });
});
