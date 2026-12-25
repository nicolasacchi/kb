// @vitest-environment jsdom
// The containers pane asks the daemon for its rows. What matters: a cut list
// says so, the old rows stay while a filter loads, and a symbol opened from a
// link works although the cut list does not hold it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as React from "react";
import { createRoot, type Root } from "react-dom/client";
import { act } from "react-dom/test-utils";
import { MemoryRouter, Route, Routes, useSearchParams } from "react-router";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import Browser from "./Browser";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

interface Row {
  path: string;
  name: string;
  kind: string;
  line_start: number;
  container: string | null;
}
const row = (name: string, kind: string, path: string, line = 1, container: string | null = null): Row => ({
  path,
  name,
  kind,
  line_start: line,
  container,
});

/// What the fake daemon answers per filter; a promise holds the answer back.
type Answer = { matches: Row[]; total: number };
let answers: Record<string, Answer | Promise<Answer>>;
let askedFor: string[];
let fileSymbols: Row[];
let selected = "";

function UrlSpy() {
  const [params] = useSearchParams();
  selected = params.get("symbol") ?? "";
  return null;
}

let root: Root | null = null;
async function wait(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}
async function openPage(symbol?: string): Promise<HTMLElement> {
  const host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const url = `/r/demo/~browser${symbol ? `?symbol=${encodeURIComponent(symbol)}` : ""}`;
  act(() =>
    root!.render(
      React.createElement(
        QueryClientProvider,
        { client: new QueryClient({ defaultOptions: { queries: { retry: false } } }) },
        React.createElement(
          MemoryRouter,
          { initialEntries: [url] },
          React.createElement(UrlSpy),
          React.createElement(
            Routes,
            null,
            React.createElement(Route, { path: "/r/:repo/~browser", element: React.createElement(Browser) }),
          ),
        ),
      ),
    ),
  );
  await wait(200);
  return host;
}

function names(host: HTMLElement): (string | null)[] {
  return [...host.querySelectorAll("[data-kbc-browser-container]")].map((r) =>
    r.getAttribute("data-kbc-browser-container"),
  );
}
async function click(host: HTMLElement, selector: string) {
  act(() => host.querySelector<HTMLElement>(selector)!.click());
  await wait(50);
}
function typeFilter(host: HTMLElement, text: string) {
  const input = host.querySelector<HTMLInputElement>("[data-kbc-browser-filter]")!;
  act(() => {
    // React's own value tracker would swallow a plain assignment.
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

describe("symbol browser: the containers list", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    answers = {};
    askedFor = [];
    fileSymbols = [];
    globalThis.fetch = (async (input: string) => {
      const url = new URL(input, "http://daemon");
      let body: unknown = { supertypes: [], subtypes: [], callers: [], callees: [] };
      if (url.pathname === "/api/symbols") {
        expect(url.searchParams.get("top")).toBe("1");
        const q = url.searchParams.get("q")!;
        askedFor.push(q);
        body = { repo: "demo", q, ...((await answers[q]) ?? { matches: [], total: 0 }) };
      } else if (url.pathname === "/api/file") {
        body = { lang: "rust", encoding: "utf8", content: "", symbols: fileSymbols };
      }
      return { ok: true, status: 200, json: async () => body };
    }) as unknown as typeof fetch;
  });

  afterEach(() => {
    act(() => root?.unmount());
    root = null;
    document.body.innerHTML = "";
    vi.useRealTimers();
  });

  it("keeps the daemon's order and says when the list is cut", async () => {
    answers[""] = { matches: [row("Zeta", "struct", "z.rs"), row("alpha", "fn", "a.rs")], total: 6231 };
    const host = await openPage();
    expect(names(host)).toEqual(["Zeta", "alpha"]);
    expect(host.querySelector("[data-kbc-browser-cut]")!.textContent).toBe("2 of 6,231. Type to narrow.");
  });

  it("says nothing about a cut when all rows are there", async () => {
    answers[""] = { matches: [row("Zeta", "struct", "z.rs")], total: 1 };
    const host = await openPage();
    expect(names(host)).toEqual(["Zeta"]);
    expect(host.querySelector("[data-kbc-browser-cut]")).toBeNull();
  });

  it("asks once after the typing stops, and the old rows stay until the answer", async () => {
    answers[""] = { matches: [row("Zeta", "struct", "z.rs")], total: 1 };
    let answer: (a: Answer) => void = () => undefined;
    answers["inv"] = new Promise((resolve) => {
      answer = resolve;
    });
    const host = await openPage();
    typeFilter(host, "in");
    await wait(100);
    typeFilter(host, "inv");
    await wait(149);
    expect(askedFor).toEqual([""]);
    await wait(10);
    expect(askedFor).toEqual(["", "inv"]);
    expect(names(host)).toEqual(["Zeta"]);
    answer({ matches: [row("Invoice", "class", "i.rb")], total: 1 });
    await wait(10);
    expect(names(host)).toEqual(["Invoice"]);
  });

  it("tells an empty filter result from a repo with nothing indexed", async () => {
    const host = await openPage();
    const empty = () => host.querySelector('[data-kbc-browser-pane="containers"] [data-kbc-empty]')!.textContent;
    expect(empty()).toContain("No containers");
    typeFilter(host, "nope");
    await wait(200);
    await wait(50); // the answer to what was asked in the first wait
    expect(empty()).toContain("No matches");
    expect(empty()).toContain("nope");
  });

  it("a type from a link that the cut list does not hold is asked for by name and works", async () => {
    answers[""] = { matches: [row("Alpha", "struct", "a.rs"), row("Beta", "struct", "b.rs")], total: 6231 };
    answers["Far z/far.rs"] = {
      matches: [row("Faraway", "struct", "z/far.rs", 9), row("Far", "struct", "z/far.rs", 3)],
      total: 2,
    };
    fileSymbols = [row("Far", "struct", "z/far.rs", 3), row("go", "method", "z/far.rs", 5, "Far")];
    const host = await openPage("z/far.rs#Far#3");
    expect(names(host)).toEqual(["Far", "Alpha", "Beta"]);
    const far = '[data-kbc-browser-container="Far"]';
    expect(host.querySelector(far)!.getAttribute("aria-selected")).toBe("true");

    // The member keeps its type: without the kind it would become a container itself.
    await click(host, '[data-kbc-browser-member="go"]');
    expect(selected).toBe("z/far.rs#go#5@Far");
    expect(host.querySelector(far)!.getAttribute("aria-selected")).toBe("true");

    // Picking another row does not move the list.
    await click(host, '[data-kbc-browser-container="Beta"]');
    expect(names(host)).toEqual(["Far", "Alpha", "Beta"]);
  });

  it("a type hidden by the filter keeps its members' links right", async () => {
    answers[""] = { matches: [row("Far", "struct", "z/far.rs", 3)], total: 1 };
    fileSymbols = [row("Far", "struct", "z/far.rs", 3), row("go", "method", "z/far.rs", 5, "Far")];
    const host = await openPage("z/far.rs#Far#3");
    typeFilter(host, "nope");
    await wait(200);
    await wait(50); // the answer to what was asked in the first wait
    expect(names(host)).toEqual([]);
    await click(host, '[data-kbc-browser-member="go"]');
    expect(selected).toBe("z/far.rs#go#5@Far");
  });
});
