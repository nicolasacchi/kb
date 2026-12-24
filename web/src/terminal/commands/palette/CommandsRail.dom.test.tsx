// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const toastErr = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
vi.mock("../../../hooks/useIsMobile", () => ({ useIsMobile: () => false, usePhonePanel: () => false }));

import { TermRailContext } from "../../rail/context";
import { railTabs } from "../../rail/registry";
import "../../rail/registerTabs";
import { CommandsRail } from "./CommandsRail";
import { CATALOGUE, installDialogPolyfill, rigFetch, wrap, type Rig } from "./paletteTestkit";
import { clearDrafts } from "../../drafts";

let rig: Rig;
beforeEach(() => {
  toastErr.mockReset();
  rig = rigFetch();
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.unstubAllGlobals();
});

function mountRail(harness = "claude") {
  return render(
    wrap(
      <div data-testid="kb-terminal">
        <textarea className="xterm-helper-textarea" />
        <TermRailContext.Provider value={{ termId: "t9", harness }}>
          <CommandsRail />
        </TermRailContext.Provider>
      </div>,
    ),
  );
}

describe("CommandsRail", () => {
  it("renders the harness's list inline (no dialog) with 40 px rows", async () => {
    mountRail();
    await waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.querySelector(".kb-cmdp--rail")).not.toBeNull();
    const rows = screen.getAllByTestId("kb-cmdp-row");
    expect(rows.every((r) => r.classList.contains("kb-cmdp__row"))).toBe(true);
    expect(screen.queryAllByText("/shake")).toEqual([]);
  });

  it("sends through the same paths, for this terminal, and focuses the pane", async () => {
    mountRail();
    await waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());
    fireEvent.click(screen.getAllByText("/compact")[0]);
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.calls.find((c) => c.url.endsWith("/paste"))?.url).toContain("/api/terms/t9/paste");
    expect(rig.drive()[0]).toEqual({ op: "paste", body: { text: "/compact" } });
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector(".xterm-helper-textarea")));
  });

  it("leaves the focus alone when the operator has moved on before the answer", async () => {
    mountRail();
    await waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());
    const elsewhere = document.body.appendChild(document.createElement("input"));
    fireEvent.click(screen.getAllByText("/compact")[0]);
    elsewhere.focus();
    await waitFor(() => expect(rig.drive()).toHaveLength(1));
    await waitFor(() => expect(document.querySelector("[disabled]")).toBeNull());
    await new Promise((r) => setTimeout(r, 20));
    expect(document.activeElement).toBe(elsewhere);
    elsewhere.remove();
  });

  it("registerTabs replaces the commands placeholder", () => {
    const tab = railTabs().find((t) => t.id === "commands");
    expect(tab?.label).toBe("Commands");
    expect((tab?.node as { type: unknown }).type).toBe(CommandsRail);
  });
});

describe("typed arguments (drafts.ts)", () => {
  const field = () => screen.getByPlaceholderText("A file") as HTMLTextAreaElement;

  it("on their way cannot be sent again by a tab that comes back", async () => {
    let answer!: () => void;
    const held = new Promise<void>((r) => {
      answer = r;
    });
    const real = globalThis.fetch;
    vi.stubGlobal("fetch", async (url: string, init?: RequestInit) => {
      const reply = await real(url, init);
      if (url.endsWith("/paste")) await held;
      return reply;
    });
    const one = mountRail();
    fireEvent.click((await screen.findAllByText("/add"))[0]);
    fireEvent.change(field(), { target: { value: "notes.md" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(rig.drive()).toHaveLength(1));
    one.unmount();
    mountRail();
    expect(((await screen.findByRole("button", { name: "Send" })) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.submit(field().closest("form")!);
    answer();
    await waitFor(() => expect(screen.queryByPlaceholderText("A file")).toBeNull());
    expect(rig.drive()).toHaveLength(1);
  });

  it("stay when the Claude warning is declined", async () => {
    installDialogPolyfill();
    const catalogue = structuredClone(CATALOGUE);
    const add = catalogue.harnesses.claude.groups[1].items[0];
    add.text = "/{path}";
    rig = rigFetch({ catalogue });
    mountRail();
    fireEvent.click((await screen.findAllByText("/add"))[0]);
    fireEvent.change(field(), { target: { value: "bg" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(false));
    expect(field().value).toBe("bg");
    expect(rig.drive()).toHaveLength(0);
  });

  it("wait while the tab is off the page, take no focus when they are back, and are gone once sent", async () => {
    const one = mountRail();
    await waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());
    fireEvent.click((await screen.findAllByText("/add"))[0]);
    fireEvent.change(field(), { target: { value: "notes.md" } });
    one.unmount();
    const two = mountRail();
    await waitFor(() => expect(field()).toBeTruthy());
    expect(field().value).toBe("notes.md");
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(rig.drive()).toHaveLength(1));
    await waitFor(() => expect(screen.queryByPlaceholderText("A file")).toBeNull());
    two.unmount();
    mountRail();
    await waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());
    expect(screen.queryByPlaceholderText("A file")).toBeNull();
  });
});
