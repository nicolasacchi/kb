// @vitest-environment jsdom
//
// The ways to the browser view: they show only while a browser is open, and open the view of their own terminal.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import { AskBrowserButton, BrowserLine } from "./BrowserDoor";
import { mkStatus } from "./testKit";
import { termBrowserKey } from "./useTermBrowser";

const m = vi.hoisted(() => ({ browser: true as boolean | undefined }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal: { enabled: true, browser: m.browser } }) }));

let asked: string[];
let answer: () => Response;
let qc: QueryClient;
const json = (status: number, body: unknown): Response => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const QUESTION = "Please log in to the shop in the kb browser.";

beforeEach(() => {
  m.browser = true;
  asked = [];
  answer = () => json(200, mkStatus());
  qc = new QueryClient();
  vi.stubGlobal("fetch", vi.fn(async (input: string | URL) => {
    asked.push(new URL(String(input), "http://kb.test").pathname);
    return answer();
  }));
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function At() {
  const at = useLocation();
  return <p data-testid="at">{at.pathname + at.search}</p>;
}
const draw = (text: string) =>
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter initialEntries={["/terminals/t1"]}>
        <BrowserLine termId="t1" />
        <AskBrowserButton termId="t1" text={text} className="x" />
        <At />
      </MemoryRouter>
    </QueryClientProvider>,
  );

describe("the doors to the browser", () => {
  it("the Now tab says who drives, and opens the view", async () => {
    draw("A question of another kind");
    await waitFor(() => expect(screen.getByTestId("now-browser").textContent).toContain("The agent is using it."));
    expect(screen.queryByTestId("ask-browser")).toBeNull();
    fireEvent.click(screen.getByTestId("now-browser-open"));
    expect(screen.getByTestId("at").textContent).toBe("/terminals/t1?browser=t1");
    // One word is kept, never the address of the page.
    expect(qc.getQueryData(termBrowserKey("t1"))).toBe("agent");
  });

  it("a question that says kb browser gets a button", async () => {
    draw(QUESTION);
    await waitFor(() => expect(screen.getByTestId("ask-browser")).toBeTruthy());
    fireEvent.click(screen.getByTestId("ask-browser"));
    expect(screen.getByTestId("at").textContent).toBe("/terminals/t1?browser=t1");
  });

  it.each([
    ["no page is open", () => json(200, mkStatus({ state: "none", page: null }))],
    ["the runner is too old", () => json(409, { type: "urn:kb:errors:terminal-runner-too-old", detail: "old" })],
  ])("none while %s", async (_why, a) => {
    answer = a;
    draw(QUESTION);
    await waitFor(() => expect(asked).toHaveLength(1));
    await waitFor(() => expect(qc.isFetching()).toBe(0));
    expect(screen.queryByTestId("now-browser")).toBeNull();
    expect(screen.queryByTestId("ask-browser")).toBeNull();
  });

  it.each([false, undefined])("a daemon that has it off, or is too old, is not asked", async (browser) => {
    m.browser = browser;
    draw(QUESTION);
    await new Promise((r) => setTimeout(r, 20));
    expect(asked).toEqual([]);
    expect(screen.queryByTestId("ask-browser")).toBeNull();
  });
});
