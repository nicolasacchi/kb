// @vitest-environment jsdom
// PHONEMIN: the Commands sheet offers Find only when a PhoneFindContext is present, and pressing it
// closes the sheet and opens the bar without taking focus on pointer down.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../../lib/toast", () => ({ toast: { err: vi.fn(), ok: vi.fn(), info: vi.fn() } }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: true }) }));

import { rigFetch, wrap } from "../commands/palette/paletteTestkit";
import { CommandSheet } from "./CommandSheet";
import { PhoneFindContext } from "./phoneFind";
import type { Drive } from "./driveApi";

beforeEach(() => {
  rigFetch();
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  document.body.innerHTML = "";
});

const drive: Drive = { termId: "t9", harness: "claude", viewer: "ws-abc1234567", confirm: vi.fn(async () => true) };

describe("CommandSheet Find entry", () => {
  it("without a find context there is no Find button", () => {
    render(wrap(<CommandSheet drive={drive} onClose={vi.fn()} />));
    expect(screen.queryByTestId("kb-term-phone-find")).toBeNull();
  });

  it("with one, Find closes the sheet and opens the bar (and takes no focus on press)", () => {
    const open = vi.fn();
    const onClose = vi.fn();
    render(wrap(<PhoneFindContext.Provider value={{ open }}><CommandSheet drive={drive} onClose={onClose} /></PhoneFindContext.Provider>));
    const btn = screen.getByTestId("kb-term-phone-find");
    const down = new Event("pointerdown", { bubbles: true, cancelable: true });
    act(() => {
      btn.dispatchEvent(down);
    });
    expect(down.defaultPrevented).toBe(true);
    fireEvent.click(btn);
    expect(open).toHaveBeenCalledTimes(1);
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});
