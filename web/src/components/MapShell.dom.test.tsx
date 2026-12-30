// @vitest-environment jsdom
//
// The map as home has ONE column beside the map: the chosen dot's details above
// the chosen set, with the set's actions once.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import MapShell from "./MapShell";
import ConfirmProvider from "./ConfirmProvider";
import type { DocSummary } from "../api/client";
import { toast } from "../lib/toast";

vi.mock("../api/sse", () => ({ sse: { subscribeEvent: () => () => {}, onResync: () => () => {} } }));

const doc = (id: string, x: number, y: number): DocSummary => ({
  id,
  title: `Doc ${id}`,
  path: `${id}.html`,
  folder: "notes",
  source_relative: `${id}.html`,
  word_count: 1,
  mtime_unix: 1,
  atlas_x: x,
  atlas_y: y,
});
const DOCS = [doc("a", 0.1, 0.1), doc("b", 0.9, 0.9)];

const context = new Proxy<Record<string, unknown>>(
  {},
  { get: (t, k) => t[k as string] ?? (() => undefined), set: () => true },
);

beforeEach(() => {
  localStorage.clear();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(context as never);
  vi.spyOn(HTMLCanvasElement.prototype, "getBoundingClientRect").mockReturnValue({
    left: 0, top: 0, width: 600, height: 360, right: 600, bottom: 360, x: 0, y: 0, toJSON: () => ({}),
  });
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  // No answer from a daemon: nothing here depends on one.
  vi.stubGlobal("fetch", vi.fn(() => new Promise<Response>(() => {})));
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
const tree = (kb: string) => (
  <QueryClientProvider client={qc}>
    <ConfirmProvider>
      <MemoryRouter>
        <MapShell kb={kb} docs={DOCS} />
      </MemoryRouter>
    </ConfirmProvider>
  </QueryClientProvider>
);

const canvas = (c: HTMLElement) => c.querySelector<HTMLCanvasElement>("canvas.atlas__canvas")!;

function chooseDot(c: HTMLElement) {
  const [x, y] = canvas(c).getAttribute("data-first-dot")!.split(",").map(Number);
  fireEvent.click(canvas(c), { clientX: x, clientY: y });
}

function chooseSet(c: HTMLElement) {
  fireEvent.click(c.querySelector('[data-kb-act="atlas-lasso"]')!);
  const at = (clientX: number, clientY: number) => ({ clientX, clientY, button: 0 });
  fireEvent.mouseDown(canvas(c), at(0, 0));
  fireEvent.mouseMove(canvas(c), at(600, 0));
  fireEvent.mouseMove(canvas(c), at(600, 360));
  fireEvent.mouseMove(canvas(c), at(0, 360));
  fireEvent.mouseUp(canvas(c), at(0, 360));
}

describe("the map as home", () => {
  it("with nothing chosen says what to do and offers the list", () => {
    const { container } = render(tree("canon"));
    const panel = screen.getByTestId("map-shell-panel");
    expect(panel.textContent).toContain("Nothing chosen yet.");
    expect(panel.textContent).toContain("Turn on lasso in the map's bar and draw around some documents.");
    expect(screen.getByRole("link", { name: "Go to the list" })).toBeTruthy();
    expect(container.querySelector(".kb-atlas-insp")).toBeNull();
    expect(container.querySelector(".map-shell__rows")).toBeNull();
  });

  it("has one column: the dot's details and the set, even when the stored choice is shrunk", () => {
    localStorage.setItem("kb:inspector-collapsed.atlas", "true");
    const { container } = render(tree("canon"));
    chooseDot(container);
    chooseSet(container);
    expect(container.querySelectorAll("aside").length).toBe(1);
    const panel = screen.getByTestId("map-shell-panel");
    expect(panel.querySelector(".kb-atlas-insp__title")).not.toBeNull();
    expect(screen.queryByRole("button", { name: "Shrink panel" })).toBeNull();
    expect(screen.getByRole("heading", { name: "Chosen documents" })).toBeTruthy();
    expect(panel.textContent).toContain("2 of 2");
    expect(panel.querySelectorAll(".map-shell__rows > li").length).toBe(2);
    expect(screen.getAllByRole("region", { name: "atlas working set" }).length).toBe(1);
  });

  it("keeps the keyboard in the panel when the dot is cleared", async () => {
    const { container } = render(tree("canon"));
    chooseDot(container);
    const clear = container.querySelector<HTMLElement>('.kb-atlas-insp [aria-label="Clear selection"]')!;
    clear.focus();
    fireEvent.click(clear);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("map-shell-panel")));
    expect(container.querySelector(".kb-atlas-insp")).toBeNull();
  });

  it("says so when a similar document is not drawn on the map", async () => {
    const said = vi.spyOn(toast, "info").mockImplementation(() => undefined as never);
    vi.stubGlobal(
      "fetch",
      vi.fn((url: unknown) =>
        String(url).includes("/atlas/similar/")
          ? Promise.resolve(
              new Response(
                JSON.stringify({ neighbors: [{ id: "gone", title: "Not here", source_relative: "gone.html", cosine: 0.5 }] }),
                { status: 200, headers: { "Content-Type": "application/json" } },
              ),
            )
          : new Promise<Response>(() => {}),
      ),
    );
    const { container } = render(tree("third"));
    chooseDot(container);
    fireEvent.click(await screen.findByRole("button", { name: "Not here" }));
    expect(said).toHaveBeenCalledWith("This document is not drawn on the map right now.");
    expect(container.querySelector(".kb-atlas-insp__title")!.textContent).toBe("Doc a");
  });

  it("forgets the chosen dot and the chosen set when the kb changes", () => {
    const view = render(tree("canon"));
    chooseDot(view.container);
    expect(view.container.querySelector(".kb-atlas-insp__title")).not.toBeNull();
    chooseSet(view.container);
    expect(view.container.querySelector("[data-map-shell-selected]")!.getAttribute("data-map-shell-selected")).toBe("2");
    view.rerender(tree("other"));
    expect(view.container.querySelector("[data-map-shell-selected]")!.getAttribute("data-map-shell-selected")).toBe("0");
    expect(view.container.querySelector(".kb-atlas-insp__title")).toBeNull();
  });
});
