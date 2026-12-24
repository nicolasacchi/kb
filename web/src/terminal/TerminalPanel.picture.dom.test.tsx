// @vitest-environment jsdom
// The picture viewer in the phone's panel: it shows the picture the picture layer reports, beside the
// terminal's sheet, and closing it leaves the sheet open. The engine, the session and the phone view
// are faked; the sheet and the viewer are real.

import { act } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { OpenPicture } from "./gfx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const seam = vi.hoisted(() => ({
  onProfile: null as null | ((p: unknown) => void),
  onOpenPicture: null as null | ((p: OpenPicture) => void),
}));

vi.mock("../hooks/useIsMobile", () => ({ useIsMobile: () => true, usePhonePanel: () => true }));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    options = {};
    unicode = { versions: ["15-graphemes"], activeVersion: "" };
    parser = { registerOscHandler: () => ({ dispose() {} }) };
    buffer = { active: { viewportY: 0, baseY: 0, length: 0 } };
    loadAddon(): void {}
    attachCustomKeyEventHandler(): void {}
    registerLinkProvider(): void {}
    onScroll(): void {}
    onWriteParsed(): void {}
    onTitleChange(): void {}
    onBell(): void {}
    onData(): void {}
    onBinary(): void {}
    blur(): void {}
    dispose(): void {}
  },
}));
vi.mock("@xterm/addon-image", () => ({ ImageAddon: class {} }));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class {} }));
vi.mock("@xterm/addon-unicode-graphemes", () => ({ UnicodeGraphemesAddon: class {} }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("./replyGuards", () => ({ installReplyGuards: () => {} }));
vi.mock("./pins", () => ({ profileMatchesBundle: () => true }));
vi.mock("./theme", () => ({ readTheme: () => ({}) }));
vi.mock("./session", async () => {
  const { FakeTermSession } = await import("./session.testkit");
  return {
    TermSession: class extends FakeTermSession {
      constructor(o: { callbacks: { onProfile(p: unknown): void } }) {
        super();
        seam.onProfile = o.callbacks.onProfile;
      }
    },
  };
});
vi.mock("../hooks/useLiveSessions", async (orig) => ({
  ...(await orig<typeof import("../hooks/useLiveSessions")>()),
  useLiveSessions: () => ({ rows: [], loading: false }),
}));
vi.mock("./useTerms", () => ({ useTerms: () => ({ terms: [], isLoading: false }), isHeldTerm: () => false }));
vi.mock("./phone/PhoneTerminal", () => ({
  PhoneTerminal: (p: { hostRef: { current: HTMLDivElement | null } }) => (
    <div data-kb-term-root="">
      <div ref={p.hostRef} />
      <textarea data-testid="typing" />
    </div>
  ),
  attachTerm: () => {},
}));
vi.mock("./phone/DriveDock", () => ({ DriveDock: () => null }));
vi.mock("./gfx", () => ({
  attachGfx: (_t: unknown, o: { onOpenPicture(p: OpenPicture): void }) => {
    seam.onOpenPicture = o.onOpenPicture;
    return {
      dispose() {},
      markLive() {},
      setTheme() {},
      media: { pin() {}, unpin() {}, peek: () => ({ url: "blob:test/pic" }) },
    };
  },
}));

import { TerminalPanel } from "./TerminalPanel";
import { clearPool } from "./enginePool";

const PROFILE = { t: "profile", cols: 80, rows: 24, scrollback: 5000, theme: null };
const PIC: OpenPicture = { id: 5, sha: "c".repeat(64), mime: "image/png", w: 40, h: 20 };

/** The platform's Back: it closes the newest watcher that is still there. */
let watchers: Array<{ onclose: (() => void) | null }> = [];
class FakeCloseWatcher {
  onclose: (() => void) | null = null;
  constructor() {
    watchers.push(this);
  }
  destroy(): void {
    watchers = watchers.filter((w) => w !== this);
  }
}
const back = (): void => act(() => watchers.pop()!.onclose!());

const onClose = vi.fn();
let host: HTMLElement;
let root: Root;

const viewer = (): HTMLElement | null => document.querySelector<HTMLElement>('[data-testid="kb-term-lightbox"]');
const typing = (): HTMLElement => document.querySelector<HTMLElement>('[data-testid="typing"]')!;
const press = (el: Element, key: string): KeyboardEvent => {
  const ev = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  act(() => void el.dispatchEvent(ev));
  return ev;
};

beforeEach(async () => {
  clearPool();
  onClose.mockReset();
  watchers = [];
  vi.stubGlobal("CloseWatcher", FakeCloseWatcher);
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  await act(async () =>
    root.render(
      <QueryClientProvider client={new QueryClient()}>
        <TerminalPanel termId="abcd1234" sid="s1" harness="omp" onClose={onClose} />
      </QueryClientProvider>,
    ),
  );
  await act(async () => seam.onProfile!(PROFILE));
});

afterEach(() => {
  act(() => root.unmount());
  clearPool();
  host.remove();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(document, "fullscreenElement");
});

it("shows the opened picture outside the sheet; Escape closes it alone and the input has the focus again", () => {
  typing().focus();
  expect(viewer()).toBeNull();
  act(() => seam.onOpenPicture!(PIC));
  expect(viewer()!.querySelector("img")!.getAttribute("src")).toBe("blob:test/pic");
  expect(document.activeElement).toBe(viewer());
  expect(viewer()!.closest("[data-kb-sheet]")).toBeNull();
  // The browser would close the sheet for an Escape nobody prevented.
  expect(press(viewer()!, "Escape").defaultPrevented).toBe(true);
  expect(viewer()).toBeNull();
  expect(document.activeElement).toBe(typing());
  expect(onClose).not.toHaveBeenCalled();
  expect(document.querySelector("[data-kb-sheet]")).not.toBeNull();
});

it("Back closes the viewer before the sheet, with no history entry of its own", () => {
  const entries = window.history.length;
  act(() => seam.onOpenPicture!(PIC));
  back();
  expect(viewer()).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
  expect(window.history.length).toBe(entries);
  back();
  expect(onClose).toHaveBeenCalledTimes(1);
});

it("shows it inside the terminal while that is the full-screen element", () => {
  const full = document.querySelector("[data-kb-term-root]")!;
  Object.defineProperty(document, "fullscreenElement", { configurable: true, value: full });
  act(() => seam.onOpenPicture!(PIC));
  expect(full.contains(viewer())).toBe(true);
  // Still not the sheet's: its own Tab round and Escape do not see the key.
  press(viewer()!, "Escape");
  expect(viewer()).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
});

it("leaving full screen takes an open picture out of the sheet at once, and the focus with it", () => {
  typing().focus();
  const full = document.querySelector("[data-kb-term-root]")!;
  Object.defineProperty(document, "fullscreenElement", { configurable: true, value: full });
  act(() => seam.onOpenPicture!(PIC));
  Object.defineProperty(document, "fullscreenElement", { configurable: true, value: null });
  act(() => void document.dispatchEvent(new Event("fullscreenchange")));
  expect(viewer()!.parentElement).toBe(document.body);
  expect(document.activeElement).toBe(viewer());
  press(viewer()!, "Escape");
  expect(document.activeElement).toBe(typing());
});
