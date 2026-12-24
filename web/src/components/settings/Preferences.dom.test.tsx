// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { SINGLE_KEYS_KEY, getSingleKeys, resetSingleKeysForTest, setSingleKeys } from "../../lib/singleKeys";
import Preferences from "./Preferences";

vi.mock("../../hooks/useKbs", () => ({ useKbs: () => ({ data: [] }) }));
vi.mock("../DaemonsManager", () => ({ default: () => null }));
vi.mock("../../api/prefs", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../api/prefs")>()),
  patchSettingsDebounced: () => undefined,
}));

beforeEach(() => {
  window.localStorage.clear();
  resetSingleKeysForTest();
});
afterEach(cleanup);

it("the Single-key shortcuts box is ticked by default, turns them off and on, and follows a change made elsewhere", () => {
  render(<Preferences />);
  const box = screen.getByRole<HTMLInputElement>("checkbox", { name: "Single-key shortcuts" });
  expect(box.checked).toBe(true);
  fireEvent.click(box);
  expect(box.checked).toBe(false);
  expect(getSingleKeys()).toBe(false);
  expect(window.localStorage.getItem(SINGLE_KEYS_KEY)).toBe("off");
  act(() => setSingleKeys(true));
  expect(box.checked).toBe(true);
});
