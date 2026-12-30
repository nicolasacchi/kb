// @vitest-environment jsdom
// FILESTAB - the time of a row: its age in the text, the date and time of this computer's zone in the title.
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { RailClock, When } from "./railShared";

const AT = Date.UTC(2026, 0, 15, 23, 30) / 1000;

beforeEach(() => {
  // A computer in Tokyo. A zone that the code asked for itself would win over it.
  const inWords = Date.prototype.toLocaleString;
  vi.spyOn(Date.prototype, "toLocaleString").mockImplementation(function (this: Date, _lang?: unknown, how?: Intl.DateTimeFormatOptions) {
    return inWords.call(this, "en-GB", { timeZone: "Asia/Tokyo", ...how });
  });
  vi.useFakeTimers({ toFake: ["Date", "setInterval", "clearInterval"] });
  vi.setSystemTime((AT + 720) * 1000);
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("says the age, and the local date and time in the title", () => {
  const { container } = render(<When unix={AT} />);
  const time = container.querySelector("time")!;
  expect(time.textContent).toBe("12m ago");
  expect(time.dateTime).toBe("2026-01-15T23:30:00.000Z");
  // Half past eleven in the evening in UTC is the next morning there.
  expect(time.title).toContain("16 January 2026");
  expect(time.title).toContain("08:30");
});

it("the ages of a tab go on by themselves, by one clock", async () => {
  render(
    <RailClock>
      <When unix={AT} />
    </RailClock>,
  );
  expect(screen.getByText("12m ago")).toBeTruthy();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5 * 60_000);
  });
  expect(screen.getByText("17m ago")).toBeTruthy();
});

it("a time that is not known is not shown", () => {
  const { container } = render(
    <>
      <When unix={0} />
      <When unix={Number.NaN} />
      <When unix={1e15} />
    </>,
  );
  expect(container.innerHTML).toBe("");
});
