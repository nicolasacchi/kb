// @vitest-environment jsdom
//
// PHINPREF - the "Terminal" Settings tab (browser-local terminal prefs) exists
// only for a terminal-admitted caller, and `/settings#terminal` selects it.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router-dom";
import Settings from "./settings";
import ConfirmProvider from "../components/ConfirmProvider";

let admitted: boolean | null;
vi.mock("../hooks/useArtifactHost", async (orig) => {
  const real = await orig<typeof import("../hooks/useArtifactHost")>();
  return {
    ...real,
    useIdentity: () => (admitted === null ? null : ({ terminal_admitted: admitted } as never)),
  };
});

beforeEach(() => {
  localStorage.clear();
  window.location.hash = "";
  vi.stubGlobal(
    "fetch",
    vi.fn(async () => {
      throw new Error("no daemon");
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

function ui() {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return (
    <QueryClientProvider client={qc}>
      <ConfirmProvider>
        <MemoryRouter>
          <Settings />
        </MemoryRouter>
      </ConfirmProvider>
    </QueryClientProvider>
  );
}

describe("Settings > Terminal tab", () => {
  it("is absent when the caller is not admitted, or the identity is unknown", () => {
    admitted = false;
    render(ui());
    expect(screen.queryByRole("tab", { name: "Terminal" })).toBeNull();
    cleanup();
    admitted = null;
    render(ui());
    expect(screen.queryByRole("tab", { name: "Terminal" })).toBeNull();
  });

  it("is present for an admitted caller and shows the direct-typing checkbox", () => {
    window.location.hash = "#terminal";
    admitted = true;
    render(ui());
    expect(screen.getByRole("tab", { name: "Terminal" }).getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("settings-phone-direct")).toBeTruthy();
    expect(screen.getByRole("group", { name: "Dark style" })).toBeTruthy();
  });
});
