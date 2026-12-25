// @vitest-environment jsdom
//
// The dock's edge: a drag and the keys change the width the stylesheets read,
// the choice is kept in this browser, a double click goes back to the usual one.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import DockGrip from "./DockGrip";
import { DOCK_WIDTH_KEY } from "../../lib/dockWidth";

const painted = () => document.documentElement.style.getPropertyValue("--kb-dock-w");
const edge = () => screen.getByRole("separator");

/** jsdom's PointerEvent, where it has one, drops the mouse fields: a MouseEvent of the right type carries them. */
function pointer(type: string, clientX: number) {
  fireEvent(edge(), new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, clientX }));
}

beforeEach(() => {
  localStorage.clear();
  Object.defineProperty(window, "innerWidth", { value: 1440, configurable: true });
});
afterEach(cleanup);

describe("DockGrip", () => {
  it("starts at the kept width", () => {
    localStorage.setItem(DOCK_WIDTH_KEY, "420");
    render(<DockGrip />);
    expect(painted()).toBe("420px");
    expect(edge().getAttribute("aria-valuenow")).toBe("420");
  });

  it("a drag to the left widens, and is stored once it ends", () => {
    render(<DockGrip />);
    pointer("pointerdown", 1000);
    pointer("pointermove", 940);
    expect(painted()).toBe("420px");
    expect(localStorage.getItem(DOCK_WIDTH_KEY)).toBeNull();
    pointer("pointerup", 940);
    expect(localStorage.getItem(DOCK_WIDTH_KEY)).toBe("420");
    pointer("pointermove", 800);
    expect(painted()).toBe("420px");
  });

  it("the arrow keys move it, a double click restores the usual width", () => {
    render(<DockGrip />);
    fireEvent.keyDown(edge(), { key: "ArrowLeft" });
    expect(painted()).toBe("376px");
    fireEvent.doubleClick(edge());
    expect(painted()).toBe("360px");
    expect(localStorage.getItem(DOCK_WIDTH_KEY)).toBeNull();
  });
});
