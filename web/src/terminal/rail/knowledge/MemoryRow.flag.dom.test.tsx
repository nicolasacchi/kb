// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const toastErr = vi.hoisted(() => vi.fn());
const toastOk = vi.hoisted(() => vi.fn());
const toastInfo = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/toast", () => ({ toast: { err: toastErr, ok: toastOk, info: toastInfo } }));

import { MemoryRow } from "./MemoryRow";
import { resetFlagStore, useFlagStore } from "./flagStore";
import { TermRailContext, type TermRailContextValue } from "../context";
import { clearDrafts } from "../../drafts";

const EVIL = "<img src=x onerror=alert(1)>";
const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": status >= 400 ? "application/problem+json" : "application/json" } });

let open: unknown[];
let write: () => Response;
let calls: Array<{ url: string; init?: RequestInit }>;

beforeEach(() => {
  open = [];
  write = () => json({ id: "c1" }, 201);
  calls = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      calls.push({ url, init });
      if (init?.method === "POST") return write();
      return json({ comments: open });
    }),
  );
});
afterEach(() => {
  cleanup();
  clearDrafts();
  resetFlagStore();
  vi.unstubAllGlobals();
  toastErr.mockReset();
  toastOk.mockReset();
  toastInfo.mockReset();
});

const row = (over: Record<string, unknown> = {}) => ({ kb: "mem", id: "m1", title: "a memory", source_relative: "m/m1.html", ...over });
const flagPosts = () => calls.filter((c) => c.init?.method === "POST");
const reason = () => screen.getByTestId("kn-flag-reason") as HTMLInputElement;
const submit = () => screen.getByTestId("kn-flag-submit") as HTMLButtonElement;

describe("MemoryRow Flag", () => {
  it("Flag opens an inline form; an empty reason blocks submit and writes nothing", () => {
    render(<ul><MemoryRow row={row()} /></ul>);
    const btn = screen.getByTestId("kn-flag");
    expect(btn.getAttribute("aria-label")).toBe("Flag a memory as wrong or outdated");
    fireEvent.click(btn);
    expect(submit().disabled).toBe(true);
    fireEvent.change(reason(), { target: { value: "   " } });
    expect(submit().disabled).toBe(true);
    fireEvent.submit(screen.getByTestId("kn-flag-form"));
    expect(calls).toHaveLength(0);
  });

  it("success posts one [kb-flag] comment, closes the form and shows the chip", async () => {
    render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "no longer true" } });
    fireEvent.click(submit());
    await waitFor(() => expect(screen.getByTestId("kn-flagged").textContent).toBe("Flagged"));
    expect(toastOk).toHaveBeenCalled();
    expect(flagPosts()).toHaveLength(1);
    expect(flagPosts()[0].url).toBe("/api/kb/mem/review/m1/comments");
    expect(JSON.parse(String(flagPosts()[0].init?.body))).toEqual({ body: "[kb-flag] no longer true", anchor: { kind: "file" }, author: "you" });
    expect(screen.queryByTestId("kn-flag-form")).toBeNull();
    // Focus lands on the "Flagged" chip (programmatically focusable), never <body>.
    const chip = screen.getByTestId("kn-flagged");
    expect(chip.getAttribute("tabindex")).toBe("-1");
    await waitFor(() => expect(document.activeElement).toBe(chip));
    const btn = screen.getByTestId("kn-flag");
    expect(btn.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(btn);
    expect(screen.queryByTestId("kn-flag-form")).toBeNull();
  });

  it("a memory in two lanes: flagged in one, the form of the other goes too", async () => {
    const both = () => (
      <ul>
        <MemoryRow row={row()} />
        <MemoryRow row={row()} />
      </ul>
    );
    const one = render(both());
    fireEvent.click(screen.getAllByTestId("kn-flag")[0]);
    fireEvent.change(reason(), { target: { value: "no longer true" } });
    one.unmount();
    render(both());
    expect(screen.getAllByTestId("kn-flag-form")).toHaveLength(2);
    fireEvent.click(screen.getAllByTestId("kn-flag-submit")[1]);
    await waitFor(() => expect(screen.getAllByTestId("kn-flagged")).toHaveLength(2));
    expect(screen.queryByTestId("kn-flag-form")).toBeNull();
    expect(flagPosts()).toHaveLength(1);
  });

  it("an already-open flag toasts info, writes nothing and shows the chip", async () => {
    open = [{ comment_id: "c0", body: "[kb-flag] earlier" }];
    render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "again" } });
    fireEvent.click(submit());
    await waitFor(() => expect(toastInfo).toHaveBeenCalledWith("Already flagged"));
    expect(flagPosts()).toHaveLength(0);
    expect(screen.getByTestId("kn-flagged")).toBeTruthy();
  });

  it.each([409, 500])("a %i keeps the form and its text and toasts the failure", async (status) => {
    write = () => json({ title: "Nope", detail: `refused ${status}` }, status);
    render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "keep this text" } });
    fireEvent.click(submit());
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith(`refused ${status}`));
    expect(reason().value).toBe("keep this text");
    expect(screen.queryByTestId("kn-flagged")).toBeNull();
    expect(submit().disabled).toBe(false);
  });

  it("Escape closes the form and returns focus to the Flag button", async () => {
    render(<ul><MemoryRow row={row()} /></ul>);
    const btn = screen.getByTestId("kn-flag");
    fireEvent.click(btn);
    expect(document.activeElement).toBe(reason());
    fireEvent.keyDown(reason(), { key: "Escape" });
    expect(screen.queryByTestId("kn-flag-form")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("kn-flag")));
  });

  it("the controls sit in Tab order: open, paste, Flag, then reason, Submit, Cancel", () => {
    const { container } = render(<ul><MemoryRow row={row()} /></ul>);
    const order = () =>
      Array.from(container.querySelectorAll<HTMLElement>("a[href],button:not([disabled]),input")).map((e) => e.getAttribute("data-testid"));
    expect(order()).toEqual(["kn-open", "kn-paste", "kn-flag"]);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "x" } });
    expect(order()).toEqual(["kn-open", "kn-paste", "kn-flag", "kn-flag-reason", "kn-flag-submit", "kn-flag-cancel"]);
    expect(Array.from(container.querySelectorAll("[tabindex]")).filter((e) => (e as HTMLElement).tabIndex > 0)).toHaveLength(0);
  });

  it("submitting the form (what Enter in the reason does) posts once", async () => {
    render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "outdated" } });
    fireEvent.submit(screen.getByTestId("kn-flag-form"));
    await waitFor(() => expect(flagPosts()).toHaveLength(1));
  });

  it("the flagged state follows the memory across rows and survives a remount", async () => {
    function Two({ flip }: { flip: boolean }) {
      const flags = useFlagStore();
      const rows = flip ? ["b", "a"] : ["a", "b"];
      return (
        <ul>
          {rows.map((k) => (
            <MemoryRow key={k} row={row({ id: "m1", title: k })} flags={flags} />
          ))}
        </ul>
      );
    }
    const { rerender } = render(<Two flip={false} />);
    // Both rows are the SAME memory (mem/m1), as when it sits in two lanes.
    fireEvent.click(screen.getAllByTestId("kn-flag")[0]);
    fireEvent.change(reason(), { target: { value: "stale" } });
    fireEvent.click(submit());
    await waitFor(() => expect(screen.getAllByTestId("kn-flagged")).toHaveLength(2));
    rerender(<Two flip={true} />);
    expect(screen.getAllByTestId("kn-flagged")).toHaveLength(2);
  });

  it("KNOWMIN: the flagged chip survives unmounting the whole tab (a rail tab switch), per terminal", async () => {
    function Tab() {
      const flags = useFlagStore();
      return (
        <ul>
          <MemoryRow row={row()} flags={flags} />
        </ul>
      );
    }
    const first = render(<Tab />);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "stale" } });
    fireEvent.click(submit());
    await waitFor(() => expect(screen.getByTestId("kn-flagged").textContent).toBe("Flagged"));
    first.unmount();
    render(<Tab />);
    expect(screen.getByTestId("kn-flagged").textContent).toBe("Flagged");
    expect(flagPosts()).toHaveLength(1);
  });

  it("KNOWMIN: flags are isolated per terminal id", async () => {
    const mk = (termId: string) => {
      function Tab() {
        const flags = useFlagStore();
        return (
          <ul>
            <MemoryRow row={row()} flags={flags} />
          </ul>
        );
      }
      return (
        <TermRailContext.Provider value={{ termId, harness: "claude", sid: "s" } as TermRailContextValue}>
          <Tab />
        </TermRailContext.Provider>
      );
    };
    const a = render(mk("tA"));
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "stale" } });
    fireEvent.click(submit());
    await waitFor(() => expect(screen.getByTestId("kn-flagged")).toBeTruthy());
    a.unmount();
    render(mk("tB"));
    expect(screen.queryByTestId("kn-flagged")).toBeNull();
    expect(screen.getByTestId("kn-flag")).toBeTruthy();
  });

  it("a row with no kb or id gets no Flag", () => {
    render(<ul><MemoryRow row={row({ id: "" })} /></ul>);
    expect(screen.queryByTestId("kn-flag")).toBeNull();
  });

  it("a markup title stays text", () => {
    const { container } = render(<ul><MemoryRow row={row({ title: EVIL })} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("kn-title").textContent).toBe(EVIL);
    expect(screen.getByTestId("kn-flag-reason").getAttribute("aria-label")).toBe(`Reason for flagging ${EVIL}`);
  });
});

describe("MemoryRow Flag focus", () => {
  it("keeps the reason input focused against a late competing focus", () => {
    render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    expect(document.activeElement).toBe(reason());
    const d = document.createElement("div");
    d.tabIndex = -1;
    document.body.appendChild(d);
    d.focus();
    expect(document.activeElement).toBe(reason());
    d.remove();
  });
});

describe("an unsent reason (drafts.ts)", () => {
  it("comes back under its memory without taking the focus; Cancel ends it", () => {
    const one = render(<ul><MemoryRow row={row()} /></ul>);
    fireEvent.click(screen.getByTestId("kn-flag"));
    fireEvent.change(reason(), { target: { value: "half a reason" } });
    one.unmount();
    const two = render(<ul><MemoryRow row={row()} /></ul>);
    expect(reason().value).toBe("half a reason");
    expect(document.activeElement).toBe(document.body);
    fireEvent.click(screen.getByTestId("kn-flag-cancel"));
    two.unmount();
    render(<ul><MemoryRow row={row()} /></ul>);
    expect(screen.queryByTestId("kn-flag-form")).toBeNull();
  });
});
