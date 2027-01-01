// @vitest-environment jsdom
// CMDSHEET - the phone Commands sheet: the palette's list and send rules inside
// a floating panel that never takes focus from the input proxy.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";

const toastErr = vi.hoisted(() => vi.fn());
vi.mock("../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));

import { clearDrafts } from "../drafts";
import { CATALOGUE, installDialogPolyfill, rigFetch, wrap, type Rig } from "../commands/palette/paletteTestkit";
import { CommandSheet } from "./CommandSheet";
import type { Drive } from "./driveApi";

let rig: Rig;
beforeEach(() => {
  toastErr.mockReset();
  rig = rigFetch();
});
afterEach(() => {
  cleanup();
  clearDrafts();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const drive = (over: Partial<Drive> = {}): Drive => ({ termId: "t9", harness: "claude", viewer: "ws-abc1234567", confirm: vi.fn(async () => true), ...over });

function mountSheet(d: Drive = drive(), onClose = vi.fn(), onTyped = vi.fn()) {
  // The proxy stub lives outside the sheet, as in the dock.
  const proxy = document.createElement("textarea");
  proxy.setAttribute("data-kb-term-input", "");
  document.body.appendChild(proxy);
  proxy.focus();
  render(wrap(<CommandSheet drive={d} onClose={onClose} onTyped={onTyped} />));
  return { proxy, onClose, onTyped };
}

const ready = () => waitFor(() => expect(screen.queryByText("Showing shipped commands")).toBeNull());

describe("CommandSheet", () => {
  it("renders only the harness's groups, as 44 px sheet rows, with no autofocused search", async () => {
    const { proxy } = mountSheet(drive({ harness: "omp" }));
    await ready();
    expect(screen.getAllByText("/shake").length).toBeGreaterThan(0);
    expect(screen.queryAllByText("/compact")).toEqual([]);
    expect(screen.queryAllByText("/config")).toEqual([]);
    expect(document.querySelector(".kb-cmdp--sheet")).not.toBeNull();
    for (const r of screen.getAllByTestId("kb-cmdp-row")) expect(r.classList.contains("kb-cmdp__row")).toBe(true);
    expect(document.activeElement).toBe(proxy);
    expect(document.activeElement).not.toBe(document.querySelector(".kb-cmdp__search"));
  });

  it("an unknown harness shows the empty text", async () => {
    mountSheet(drive({ harness: "nope" }));
    await ready();
    expect(screen.getByText("No commands for nope")).toBeTruthy();
  });

  it("a paste-mode row issues exactly one paste without Enter, with the viewer, and keeps proxy focus", async () => {
    const { proxy, onClose, onTyped } = mountSheet();
    await ready();
    fireEvent.click(screen.getAllByText("/compact")[0]);
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0]).toEqual({ op: "paste", body: { text: "/compact", viewer: "ws-abc1234567" } });
    expect(rig.drive().some((c) => c.op === "enter")).toBe(false);
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(onTyped).toHaveBeenCalled();
    expect(document.activeElement).toBe(proxy);
  });

  it("a row press prevents mousedown so it can never take focus", async () => {
    mountSheet();
    await ready();
    expect(fireEvent.mouseDown(screen.getAllByTestId("kb-cmdp-row")[0])).toBe(false);
  });

  it("a multi-line paste entry is flattened to one line", async () => {
    mountSheet();
    await ready();
    fireEvent.click(screen.getByText("/multi"));
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0].body?.text).toBe("first second");
  });

  it("a run-mode row carries enter and a refused Enter toasts", async () => {
    rig.queueDrive(200, { entered: false, enter_error: { status: 409, detail: "session is waiting on you" } });
    mountSheet();
    await ready();
    fireEvent.click(screen.getAllByText("/model")[0]);
    await waitFor(() => expect(rig.drive().length).toBeGreaterThan(0));
    expect(rig.drive()[0].body).toMatchObject({ text: "/model", enter: true });
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith("Enter not sent: session is waiting on you"));
  });

  it("an args entry shows the form, Send stays disabled until filled, and focus returns to the proxy after the send", async () => {
    const { proxy } = mountSheet();
    await ready();
    fireEvent.click(screen.getByText("/add"));
    const send = screen.getByRole("button", { name: "Send" }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    const ta = document.querySelector(".kb-cmdp__field textarea") as HTMLTextAreaElement;
    ta.focus();
    expect(document.activeElement).toBe(ta);
    fireEvent.change(ta, { target: { value: "src/a.ts\nb" } });
    expect(send.disabled).toBe(false);
    send.focus();
    fireEvent.click(send);
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0].body?.text).toBe("/add src/a.ts b");
    await waitFor(() => expect(document.activeElement).toBe(proxy));
  });

  it("Close and Esc both call onClose; the Close button never takes focus", async () => {
    const { proxy, onClose } = mountSheet();
    await ready();
    const close = screen.getByTestId("kb-drive-cmdsheet-close");
    expect(fireEvent.mouseDown(close)).toBe(false);
    expect(close.tabIndex).toBe(-1);
    // PHUI-TERM: an icon-only X with a stable name and title (one 44 px row with the title).
    expect(close.textContent).toBe("");
    expect(close.getAttribute("aria-label")).toBe("Close commands");
    expect(close.getAttribute("title")).toBe("Close commands");
    expect(close.querySelector("svg")).not.toBeNull();
    act(() => {
      close.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    fireEvent.keyDown(screen.getByTestId("kb-drive-cmdsheet"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(proxy);
  });
});

// BPHONE (a): every way out of the sheet hands the key back to the input proxy, so the soft
// keyboard does not drop. The focus starts INSIDE the sheet (the search field), which is where
// a real close can come from.
describe("CommandSheet closes without dropping the soft keyboard", () => {
  const search = (): HTMLInputElement => document.querySelector(".kb-cmdp__search") as HTMLInputElement;

  it("Close leaves the proxy focused", async () => {
    const { proxy, onClose } = mountSheet();
    await ready();
    search().focus();
    expect(document.activeElement).toBe(search());
    act(() => {
      screen.getByTestId("kb-drive-cmdsheet-close").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(proxy);
  });

  it("Escape leaves the proxy focused", async () => {
    const { proxy, onClose } = mountSheet();
    await ready();
    search().focus();
    fireEvent.keyDown(search(), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(proxy);
  });

  it("the platform close request (Android Back) leaves the proxy focused", async () => {
    class FakeWatcher {
      static last: FakeWatcher | null = null;
      oncancel: (() => void) | null = null;
      onclose: (() => void) | null = null;
      constructor() {
        FakeWatcher.last = this;
      }
      destroy(): void {}
      close(): void {}
      requestClose(): void {}
    }
    (window as unknown as { CloseWatcher?: unknown }).CloseWatcher = FakeWatcher;
    try {
      const { proxy, onClose } = mountSheet();
      await ready();
      search().focus();
      act(() => FakeWatcher.last!.onclose!());
      expect(onClose).toHaveBeenCalledTimes(1);
      expect(document.activeElement).toBe(proxy);
    } finally {
      delete (window as unknown as { CloseWatcher?: unknown }).CloseWatcher;
    }
  });

  it("the args form's Back never takes focus and leaves the proxy focused", async () => {
    const { proxy } = mountSheet();
    await ready();
    fireEvent.click(screen.getByText("/add"));
    const ta = document.querySelector(".kb-cmdp__field textarea") as HTMLTextAreaElement;
    ta.focus();
    expect(document.activeElement).toBe(ta);
    const back = screen.getByRole("button", { name: "Back" });
    expect(back.tabIndex).toBe(-1);
    expect(fireEvent.pointerDown(back)).toBe(false);
    expect(fireEvent.mouseDown(back)).toBe(false);
    fireEvent.click(back);
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
    expect(document.activeElement).toBe(proxy);
  });

  it("without direct typing there is no proxy element and nothing throws", async () => {
    const onClose = vi.fn();
    render(wrap(<CommandSheet drive={drive()} onClose={onClose} />));
    await ready();
    expect(document.querySelector("[data-kb-term-input]")).toBeNull();
    fireEvent.click(screen.getByText("/add"));
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    act(() => {
      screen.getByTestId("kb-drive-cmdsheet-close").dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    fireEvent.keyDown(screen.getByTestId("kb-drive-cmdsheet"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});

// The phone's own list of commands: the panels' Commands tab, which kept these texts, is gone.
describe("CommandSheet keeps what is typed and not sent", () => {
  const search = (): HTMLInputElement => document.querySelector(".kb-cmdp__search") as HTMLInputElement;
  const field = (): HTMLTextAreaElement => screen.getByPlaceholderText("A file") as HTMLTextAreaElement;
  const again = (d: Drive = drive(), onClose = vi.fn()) => render(wrap(<CommandSheet drive={d} onClose={onClose} />));

  it("a search waits while the sheet is closed, for its own terminal, and takes no focus when it is back", async () => {
    const { proxy } = mountSheet();
    await ready();
    fireEvent.change(search(), { target: { value: "comp" } });
    cleanup();
    const other = again(drive({ termId: "t10" }));
    expect(search().value).toBe("");
    other.unmount();
    again();
    await ready();
    expect(search().value).toBe("comp");
    expect(screen.getAllByTestId("kb-cmdp-row")).toHaveLength(1);
    expect(document.activeElement).toBe(proxy);
  });

  it("arguments wait too, take no focus when they are back, and are gone with the search once sent", async () => {
    const { proxy } = mountSheet();
    await ready();
    fireEvent.change(search(), { target: { value: "add" } });
    fireEvent.click(screen.getAllByTestId("kb-cmdp-row")[0]);
    fireEvent.change(field(), { target: { value: "notes.md" } });
    cleanup();
    proxy.focus();
    const onClose = vi.fn();
    again(drive(), onClose);
    await screen.findByPlaceholderText("A file");
    expect(field().value).toBe("notes.md");
    expect(document.activeElement).toBe(proxy);
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(rig.drive().map((c) => c.body?.text)).toEqual(["/add notes.md"]);
    cleanup();
    again();
    await ready();
    expect(screen.queryByPlaceholderText("A file")).toBeNull();
    expect(search().value).toBe("");
  });

  it("arguments on their way cannot be sent again by a sheet that comes back", async () => {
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
    mountSheet();
    await ready();
    fireEvent.click(screen.getByText("/add"));
    fireEvent.change(field(), { target: { value: "notes.md" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    await waitFor(() => expect(rig.drive()).toHaveLength(1));
    cleanup();
    again();
    expect(((await screen.findByRole("button", { name: "Send" })) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.submit(field().closest("form")!);
    answer();
    await waitFor(() => expect(screen.queryByPlaceholderText("A file")).toBeNull());
    expect(rig.drive()).toHaveLength(1);
  });

  it("arguments stay when the Claude warning is declined", async () => {
    const catalogue = structuredClone(CATALOGUE);
    catalogue.harnesses.claude.groups[1].items[0].text = "/{path}";
    rig = rigFetch({ catalogue });
    installDialogPolyfill();
    const { onClose } = mountSheet();
    await ready();
    fireEvent.click(screen.getByText("/add"));
    fireEvent.change(field(), { target: { value: "bg" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(false));
    expect(field().value).toBe("bg");
    expect(rig.drive()).toHaveLength(0);
    expect(onClose).not.toHaveBeenCalled();
  });
});

// BPHONE (c): the landscape sheet keeps the search field behind a toggle.
describe("CommandSheet search toggle (landscape phone)", () => {
  function landscape(on: boolean): void {
    vi.stubGlobal(
      "matchMedia",
      vi.fn(() => ({ matches: on, media: "", addEventListener: vi.fn(), removeEventListener: vi.fn() })),
    );
  }

  it("landscape: a kept search is shown with its field open, and takes no focus", async () => {
    landscape(true);
    const { proxy } = mountSheet();
    await ready();
    fireEvent.click(screen.getByTestId("kb-cmdp-searchtoggle"));
    fireEvent.change(document.querySelector(".kb-cmdp__search")!, { target: { value: "comp" } });
    cleanup();
    proxy.focus();
    render(wrap(<CommandSheet drive={drive()} onClose={vi.fn()} />));
    expect(screen.getByTestId("kb-cmdp-searchtoggle").getAttribute("aria-expanded")).toBe("true");
    expect((document.querySelector(".kb-cmdp__search") as HTMLInputElement).value).toBe("comp");
    expect(document.activeElement).toBe(proxy);
  });

  it("portrait: no toggle, the field is there", async () => {
    landscape(false);
    mountSheet();
    await ready();
    expect(screen.queryByTestId("kb-cmdp-searchtoggle")).toBeNull();
    expect(document.querySelector(".kb-cmdp__search")).not.toBeNull();
  });

  it("landscape: the field is hidden (not rendered, so not tabbable) until the toggle opens it, and hiding it drops the filter and returns the key", async () => {
    landscape(true);
    const { proxy } = mountSheet();
    await ready();
    const t = screen.getByTestId("kb-cmdp-searchtoggle");
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(t.hasAttribute("aria-controls")).toBe(false);
    expect(document.querySelector(".kb-cmdp__search")).toBeNull();
    // The press itself never moves focus off the proxy.
    expect(fireEvent.mouseDown(t)).toBe(false);
    expect(document.activeElement).toBe(proxy);
    fireEvent.click(t);
    expect(t.getAttribute("aria-expanded")).toBe("true");
    const field = document.querySelector(".kb-cmdp__search") as HTMLInputElement;
    expect(field).not.toBeNull();
    expect(document.activeElement).toBe(field);
    // aria-controls names the revealed input (set only while it is mounted; collapsed it points at nothing).
    expect(field.id).not.toBe("");
    expect(t.getAttribute("aria-controls")).toBe(field.id);
    expect(document.getElementById(t.getAttribute("aria-controls") as string)).toBe(field);
    fireEvent.change(field, { target: { value: "zzz-no-such" } });
    expect(screen.getByText("No match")).toBeTruthy();
    fireEvent.click(t);
    expect(t.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector(".kb-cmdp__search")).toBeNull();
    expect(screen.queryByText("No match")).toBeNull();
    expect(document.activeElement).toBe(proxy);
  });
});

