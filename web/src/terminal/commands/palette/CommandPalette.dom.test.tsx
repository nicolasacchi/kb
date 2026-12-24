// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

const toastErr = vi.hoisted(() => vi.fn());
vi.mock("../../../lib/toast", () => ({ toast: { err: toastErr, ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));
const phone = vi.hoisted(() => ({ value: false }));
vi.mock("../../../hooks/useIsMobile", () => ({ usePhonePanel: () => phone.value }));

import { publishSplit } from "../../split/splitPage";
import { CommandsButton } from "./CommandsButton";
import { resetPaletteChordForTest, setPaletteChord } from "./paletteChord";
import { focusTerminalPane } from "./sendEntry";
import { installDialogPolyfill, rigFetch, wrap, type Rig } from "./paletteTestkit";

beforeAll(installDialogPolyfill);

let rig: Rig;
beforeEach(() => {
  localStorage.clear();
  resetPaletteChordForTest();
  phone.value = false;
  toastErr.mockReset();
  rig = rigFetch();
});
afterEach(() => {
  localStorage.clear();
  resetPaletteChordForTest();
  cleanup();
  vi.unstubAllGlobals();
});

function mountPage(harness = "claude") {
  return render(
    wrap(
      <div>
        <div data-testid="kb-terminal">
          <textarea className="xterm-helper-textarea" />
        </div>
        <CommandsButton termId="t1" harness={harness} />
      </div>,
    ),
  );
}

async function openPalette(harness = "claude"): Promise<HTMLElement> {
  mountPage(harness);
  fireEvent.click(screen.getByTestId("kb-term-commands-btn"));
  const dlg = await screen.findByRole("dialog");
  await waitFor(() => expect(within(dlg).queryByText("Showing shipped commands")).toBeNull());
  return dlg;
}

const rowFor = (label: string): HTMLElement => screen.getAllByTestId("kb-cmdp-row").find((r) => r.textContent?.startsWith(label)) as HTMLElement;

describe("CommandPalette", () => {
  it("is a labelled modal dialog and lists only the terminal's harness", async () => {
    const dlg = await openPalette("claude");
    expect(dlg.getAttribute("aria-modal")).toBe("true");
    const title = document.getElementById(dlg.getAttribute("aria-labelledby") as string);
    expect(title?.textContent).toBe("Commands");
    expect(within(dlg).getAllByText("/compact").length).toBeGreaterThan(0);
    expect(within(dlg).queryAllByText("/shake")).toEqual([]);
    expect(within(dlg).getByText("Session")).toBeTruthy();
    expect(within(dlg).getByText("With arguments")).toBeTruthy();
  });

  it("says which of two terminals it types into, and nothing when there is one", async () => {
    const page = { pageId: "t1", active: "t1", activate: () => {} };
    act(() => publishSplit({ ...page, ids: ["t1", "t2"], shown: ["t1", "t2"] }));
    try {
      const dlg = await openPalette("claude");
      const to = within(dlg).getByTestId("kb-cmdp-to");
      expect(to.textContent).toBe("To the left terminal: claude");
      expect(dlg.getAttribute("aria-describedby")).toBe(to.id);
      act(() => publishSplit({ ...page, ids: ["t2", "t1"], shown: ["t2", "t1"] }));
      expect(to.textContent).toBe("To the right terminal: claude");
    } finally {
      act(() => publishSplit(null));
    }
    expect(screen.queryByTestId("kb-cmdp-to")).toBeNull();
  });

  it("lists omp's groups for an omp terminal and flags unverified entries", async () => {
    const dlg = await openPalette("omp");
    expect(within(dlg).getAllByText("/shake").length).toBeGreaterThan(0);
    expect(within(dlg).queryAllByText("/compact")).toEqual([]);
    expect(within(dlg).getByText("unverified")).toBeTruthy();
  });

  it("a verified row has a quiet title and no badge; an unverified row keeps the badge", async () => {
    const dlg = await openPalette("omp");
    const rows = within(dlg).getAllByTestId("kb-cmdp-row");
    const shake = rows.find((r) => r.textContent?.includes("/shake"));
    const tree = rows.find((r) => r.textContent?.includes("/tree"));
    expect(shake?.textContent).toContain("unverified");
    expect(shake?.getAttribute("title")).toContain("Not checked");
    expect(tree?.textContent).not.toContain("unverified");
    expect(tree?.getAttribute("title")).toBe("Checked against the official documentation on 2026-11-29");
  });

  it("an unknown harness says so", async () => {
    mountPage("codex");
    fireEvent.click(screen.getByTestId("kb-term-commands-btn"));
    expect(await screen.findByText("No commands for codex")).toBeTruthy();
  });

  it("shows a preview and a paste / run / keys badge per row", async () => {
    await openPalette();
    expect(rowFor("/compact").textContent).toContain("paste");
    expect(rowFor("/compact").textContent).toContain("Summarise the conversation");
    expect(rowFor("/model").textContent).toContain("run");
    expect(rowFor("Rewind").textContent).toContain("keys");
    expect(rowFor("Rewind").querySelector("code")?.textContent).toBe("Esc Esc");
    expect(rowFor("/compact").querySelector("code")?.textContent).toBe("/compact");
  });

  it("search ranks /comp -> /compact first and says No match when empty", async () => {
    const dlg = await openPalette();
    const search = within(dlg).getByRole("combobox");
    fireEvent.change(search, { target: { value: "/comp" } });
    const rows = screen.getAllByTestId("kb-cmdp-row");
    expect(rows[0].textContent).toContain("/compact");
    expect(search.getAttribute("aria-activedescendant")).toBe(rows[0].id);
    fireEvent.change(search, { target: { value: "zzzzqq" } });
    expect(within(dlg).getByText("No match")).toBeTruthy();
  });

  it("Up/Down move the active row", async () => {
    const dlg = await openPalette();
    const search = within(dlg).getByRole("combobox");
    const rows = screen.getAllByTestId("kb-cmdp-row");
    expect(search.getAttribute("aria-activedescendant")).toBe(rows[0].id);
    fireEvent.keyDown(search, { key: "ArrowDown" });
    expect(search.getAttribute("aria-activedescendant")).toBe(rows[1].id);
    fireEvent.keyDown(search, { key: "ArrowUp" });
    fireEvent.keyDown(search, { key: "ArrowUp" });
    expect(search.getAttribute("aria-activedescendant")).toBe(rows[rows.length - 1].id);
  });

  it("a paste-mode entry issues exactly one paste, no Enter, closes and focuses the pane", async () => {
    await openPalette();
    fireEvent.click(rowFor("/compact"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector(".xterm-helper-textarea")));
    expect(rig.drive()).toEqual([{ op: "paste", body: { text: "/compact" } }]);
  });

  it("focus is already on the pane in the same commit that removes the dialog", async () => {
    await openPalette();
    const pane = document.querySelector(".xterm-helper-textarea");
    let atRemoval: Element | null | undefined;
    // Make every scheduler slice look exhausted: React's scheduler reads
    // performance.now() at call time, so each task then yields to the host and
    // a passive effect can never share a macrotask (and its microtask-free
    // stack) with the commit that removes the dialog. This makes the old
    // useEffect ordering fail every time instead of only on a slow commit.
    let t = 0;
    const now = vi.spyOn(performance, "now").mockImplementation(() => (t += 10));
    const mo = new MutationObserver(() => {
      if (atRemoval === undefined && screen.queryByRole("dialog") === null) atRemoval = document.activeElement;
    });
    mo.observe(document.body, { childList: true, subtree: true, attributes: true });
    fireEvent.click(rowFor("/compact"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(atRemoval).not.toBeUndefined());
    mo.disconnect();
    now.mockRestore();
    expect(atRemoval).toBe(pane);
  });

  it("Enter sends the active row", async () => {
    const dlg = await openPalette();
    const search = within(dlg).getByRole("combobox");
    fireEvent.change(search, { target: { value: "/config" } });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(rig.drive()).toEqual([{ op: "paste", body: { text: "/config" } }]));
  });

  it("flattens a multi-line paste-mode text", async () => {
    await openPalette();
    fireEvent.click(rowFor("/multi"));
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0].body).toEqual({ text: "first second" });
  });

  it("a run-mode entry asks for the Enter in the same paste request", async () => {
    await openPalette();
    fireEvent.click(rowFor("/model"));
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0]).toEqual({ op: "paste", body: { text: "/model", enter: true } });
  });

  it("a chord goes through the keys route, one call per key", async () => {
    await openPalette();
    fireEvent.click(rowFor("Rewind"));
    await waitFor(() => expect(rig.drive().length).toBe(2));
    expect(rig.drive()).toEqual([
      { op: "keys", body: { keys: ["Esc"] } },
      { op: "keys", body: { keys: ["Esc"] } },
    ]);
  });

  it("a refused Enter toasts the server's reason", async () => {
    await openPalette();
    rig.queueDrive(200, { entered: false, enter_error: { status: 409, detail: "session is waiting on you" } });
    fireEvent.click(rowFor("/model"));
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith("Enter not sent: session is waiting on you"));
  });

  it("a failed request toasts and keeps the dialog open", async () => {
    await openPalette();
    rig.queueDrive(422, { detail: "multi-line-refused" });
    fireEvent.click(rowFor("/compact"));
    await waitFor(() => expect(toastErr).toHaveBeenCalledWith("multi-line-refused"));
    expect(screen.getByRole("dialog")).toBeTruthy();
  });

  it("an entry with args shows a form: Send stays disabled until filled", async () => {
    await openPalette();
    fireEvent.click(rowFor("/add"));
    const send = screen.getByRole("button", { name: "Send" }) as HTMLButtonElement;
    expect(send.disabled).toBe(true);
    expect(rig.drive()).toEqual([]);
    const field = screen.getByPlaceholderText("A file");
    fireEvent.change(field, { target: { value: "a\nb" } });
    expect(send.disabled).toBe(false);
    fireEvent.click(send);
    await waitFor(() => expect(rig.drive().length).toBe(1));
    expect(rig.drive()[0].body).toEqual({ text: "/add a b" });
  });

  it("a run-mode arg with a newline shows the invalid alert and cannot send", async () => {
    await openPalette();
    fireEvent.click(rowFor("/runarg"));
    fireEvent.change(screen.getByPlaceholderText("x"), { target: { value: "a\nb" } });
    expect(screen.getByRole("alert").textContent).toContain("control character");
    expect((screen.getByRole("button", { name: "Send" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("Esc (cancel) closes the dialog and focus returns to the button", async () => {
    const dlg = await openPalette();
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("kb-term-commands-btn")));
  });

  it("TERMUI: the Commands button is one icon of the title bar's toolbar: named, tooltipped, textless, and marked as the Commands verb", () => {
    mountPage();
    const btn = screen.getByTestId("kb-term-commands-btn");
    expect(btn.tagName).toBe("BUTTON");
    expect(btn.getAttribute("aria-label")).toBe("Commands");
    expect(btn.getAttribute("title")).toBe("Commands (Alt+K)");
    expect(btn.getAttribute("aria-haspopup")).toBe("dialog");
    expect(btn.textContent).toBe("");
    expect(btn.querySelector("svg")).not.toBeNull();
    // The bar folds it into More by this mark; it wears the bar's icon class, not a box of its own.
    expect(btn.getAttribute("data-bar-verb")).toBe("commands");
    expect(btn.className).toContain("kb-term__vbtn");
    expect(btn.className).not.toContain("kb-cmdp__open");
  });

  it("TERMUI: a button the bar has folded away cannot take focus back: the terminal gets it instead of nothing", async () => {
    const dlg = await openPalette();
    const btn = screen.getByTestId("kb-term-commands-btn");
    // What a folded (not drawn) button does in a browser: focus() is a no-op.
    btn.focus = () => {};
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector(".xterm-helper-textarea")));
  });

  it("a folded button in a title bar gives the focus back to More, where its row is, not to the terminal", async () => {
    render(
      wrap(
        <div data-testid="kb-terminal">
          <div className="kb-term__bar">
            <CommandsButton termId="t1" harness="claude" />
            <button type="button" data-testid="kb-term-more" />
          </div>
          <textarea className="xterm-helper-textarea" />
        </div>,
      ),
    );
    const btn = screen.getByTestId("kb-term-commands-btn");
    // The More row presses the folded button: the palette opens.
    fireEvent.click(btn);
    const dlg = await screen.findByRole("dialog");
    btn.focus = () => {};
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("kb-term-more")));
  });

  it("the query resets on every open", async () => {
    const dlg = await openPalette();
    fireEvent.change(within(dlg).getByRole("combobox"), { target: { value: "zz" } });
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByTestId("kb-term-commands-btn"));
    expect((within(await screen.findByRole("dialog")).getByRole("combobox") as HTMLInputElement).value).toBe("");
  });

  it("falls back to the shipped commands, with a caption, when the catalogue cannot be read", async () => {
    vi.unstubAllGlobals();
    rig = rigFetch({ commandsStatus: 500 });
    mountPage();
    fireEvent.click(screen.getByTestId("kb-term-commands-btn"));
    const dlg = await screen.findByRole("dialog");
    await waitFor(() => expect(rig.calls.some((c) => c.url.endsWith("/api/terms/commands"))).toBe(true));
    expect(within(dlg).getByText("Showing shipped commands")).toBeTruthy();
    expect(screen.getAllByTestId("kb-cmdp-row").length).toBeGreaterThan(0);
  });

  it("links to the Settings anchor", async () => {
    const dlg = await openPalette();
    expect(within(dlg).getByRole("link", { name: "Edit commands" }).getAttribute("href")).toBe("/settings#terminal-commands");
  });

  it("renders no header button on the phone panel (the rail Commands tab serves it)", () => {
    phone.value = true;
    mountPage();
    expect(screen.queryByTestId("kb-term-commands-btn")).toBeNull();
  });
});

describe("Alt+K", () => {
  const key = (init: KeyboardEventInit): KeyboardEvent => new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });

  it("opens the palette and the pane never sees it; plain k and Ctrl+K do not open it", async () => {
    mountPage();
    const pane = document.querySelector('[data-testid="kb-terminal"]') as HTMLElement;
    const seen = vi.fn();
    pane.addEventListener("keydown", seen);

    expect(pane.dispatchEvent(key({ code: "KeyK", key: "k" }))).toBe(true);
    expect(pane.dispatchEvent(key({ code: "KeyK", key: "k", ctrlKey: true }))).toBe(true);
    expect(pane.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true, shiftKey: true }))).toBe(true);
    expect(seen).toHaveBeenCalledTimes(3);
    expect(screen.queryByRole("dialog")).toBeNull();

    seen.mockClear();
    expect(pane.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true }))).toBe(false);
    expect(seen).not.toHaveBeenCalled();
    expect(await screen.findByRole("dialog")).toBeTruthy();
  });

  it("opened with the keyboard in the terminal, a dismissal gives the keyboard back to the terminal", async () => {
    mountPage();
    const input = document.querySelector(".xterm-helper-textarea") as HTMLTextAreaElement;
    input.focus();
    input.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true }));
    const dlg = await screen.findByRole("dialog");
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it("opened from the frame of a terminal that is not ready, a dismissal gives the keyboard back to that frame, never to the other terminal", async () => {
    render(
      wrap(
        <>
          <div data-kb-pane="t2">
            <div data-testid="kb-terminal">
              <textarea className="xterm-helper-textarea" />
            </div>
          </div>
          <div data-kb-pane="t1" data-active="" data-testid="frame">
            <CommandsButton termId="t1" harness="claude" />
          </div>
        </>,
      ),
    );
    act(focusTerminalPane);
    expect(document.activeElement).toBe(screen.getByTestId("frame"));
    document.activeElement!.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true }));
    fireEvent(await screen.findByRole("dialog"), new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(document.activeElement).toBe(screen.getByTestId("frame"));
  });

  it("opened by the shortcut from anywhere else, a dismissal lands on the Commands button", async () => {
    mountPage();
    window.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true }));
    const dlg = await screen.findByRole("dialog");
    fireEvent(dlg, new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("kb-term-commands-btn")));
  });

  it("the button, pressed after the shortcut was used from the terminal, takes the focus back itself", async () => {
    mountPage();
    const input = document.querySelector(".xterm-helper-textarea") as HTMLTextAreaElement;
    input.focus();
    input.dispatchEvent(key({ code: "KeyK", key: "k", altKey: true }));
    fireEvent(await screen.findByRole("dialog"), new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    fireEvent.click(screen.getByTestId("kb-term-commands-btn"));
    fireEvent(await screen.findByRole("dialog"), new Event("cancel", { cancelable: true }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("kb-term-commands-btn")));
  });

  it("stops listening when the page unmounts", () => {
    const { unmount } = mountPage();
    unmount();
    const ev = key({ code: "KeyK", altKey: true });
    window.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(false);
  });
  it("the search combobox takes focus AFTER showModal (which resets focus), not before", async () => {
    const original = HTMLDialogElement.prototype.showModal;
    // A real showModal() moves focus into the dialog's own focus-reset: model it as a blur.
    HTMLDialogElement.prototype.showModal = function (this: HTMLDialogElement) {
      (document.activeElement as HTMLElement | null)?.blur();
      this.open = true;
    };
    try {
      const dlg = await openPalette();
      expect(document.activeElement).toBe(within(dlg).getByRole("combobox"));
    } finally {
      HTMLDialogElement.prototype.showModal = original;
    }
  });

  it("an unverified row shows exactly one visible 'unverified' caption; a verified row none and keeps its title", async () => {
    const dlg = await openPalette("omp");
    const rows = within(dlg).getAllByTestId("kb-cmdp-row");
    const shake = rows.find((r) => r.textContent?.includes("/shake")) as HTMLElement;
    const tree = rows.find((r) => r.textContent?.includes("/tree")) as HTMLElement;
    const prov = within(shake).getAllByTestId("kb-cmdp-prov");
    expect(prov).toHaveLength(1);
    expect(prov[0].textContent).toBe("unverified");
    expect(shake.textContent?.match(/unverified/g)).toHaveLength(1);
    expect(within(tree).queryByTestId("kb-cmdp-prov")).toBeNull();
    expect(tree.getAttribute("title")).toContain("Checked against");
  });

  it("the landscape sheet rule folds the description but never the provenance caption", () => {
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    const proc = (globalThis as any).process as { cwd(): string; getBuiltinModule(n: string): unknown };
    const fs = proc.getBuiltinModule("node:fs") as { readFileSync(p: string, e: "utf8"): string };
    const css = fs.readFileSync(`${proc.cwd()}/src/terminal/commands/palette/palette.css`, "utf8");
    const media = css.slice(css.indexOf("@media (pointer: coarse) and (orientation: landscape)"));
    expect(media).toContain(".kb-cmdp--sheet .kb-cmdp__desc");
    expect(media).not.toContain("kb-cmdp__prov");
  });
});

describe("CMDKEYS: the palette chord is a browser-local pref", () => {
  const key = (init: KeyboardEventInit): KeyboardEvent => new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init });
  const press = (code: string): KeyboardEvent => {
    const ev = key({ code, altKey: true });
    window.dispatchEvent(ev);
    return ev;
  };

  it("Alt+J opens the palette and Alt+K no longer does; the tooltip and footer name the chord", async () => {
    setPaletteChord("alt+j");
    mountPage();
    const btn = screen.getByTestId("kb-term-commands-btn");
    expect(btn.getAttribute("aria-keyshortcuts")).toBe("Alt+J");
    expect(btn.getAttribute("title")).toBe("Commands (Alt+J)");
    expect(press("KeyK").defaultPrevented).toBe(false);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(press("KeyJ").defaultPrevented).toBe(true);
    const dlg = await screen.findByRole("dialog");
    expect(dlg.querySelector(".kb-cmdp__hint")?.textContent).toBe("Alt+J");
  });

  it("the default stays Alt+K with its tooltip", () => {
    mountPage();
    const btn = screen.getByTestId("kb-term-commands-btn");
    expect(btn.getAttribute("aria-keyshortcuts")).toBe("Alt+K");
    expect(btn.getAttribute("title")).toBe("Commands (Alt+K)");
  });

  it("off registers no listener at all, keeps the button, and shows no chord", async () => {
    setPaletteChord("off");
    const add = vi.spyOn(window, "addEventListener");
    mountPage();
    expect(add.mock.calls.filter(([t]) => t === "keydown")).toEqual([]);
    const btn = screen.getByTestId("kb-term-commands-btn");
    expect(btn.hasAttribute("aria-keyshortcuts")).toBe(false);
    expect(btn.getAttribute("title")).toBe("Commands");
    expect(press("KeyK").defaultPrevented).toBe(false);
    expect(press("KeyJ").defaultPrevented).toBe(false);
    fireEvent.click(btn);
    const dlg = await screen.findByRole("dialog");
    expect(dlg.querySelector(".kb-cmdp__hint")).toBeNull();
    add.mockRestore();
  });

  it("changing the pref live re-binds without a remount", () => {
    mountPage();
    act(() => setPaletteChord("alt+p"));
    expect(press("KeyK").defaultPrevented).toBe(false);
    expect(press("KeyP").defaultPrevented).toBe(true);
    expect(screen.getByTestId("kb-term-commands-btn").getAttribute("title")).toBe("Commands (Alt+P)");
  });
});
