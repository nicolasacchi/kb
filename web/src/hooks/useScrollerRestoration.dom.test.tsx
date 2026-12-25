// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { installMemStorage } from "../lib/memStorage.testutil";
import { useScrollerRestoration } from "./useScrollerRestoration";

function Page({ url, ready = true }: { url: string; ready?: boolean }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useScrollerRestoration(ref, url, ready);
  return <div ref={ref} data-testid="scroller" />;
}

const scroller = () => screen.getByTestId("scroller");
function scrollTo(px: number) {
  scroller().scrollTop = px;
  fireEvent.scroll(scroller());
}

beforeEach(() => void installMemStorage());
afterEach(cleanup);

describe("useScrollerRestoration", () => {
  it("brings the same URL back to where it was left, and another URL to the top", () => {
    const first = render(<Page url="/memory?q=tabs" />);
    scrollTo(420);
    first.unmount();

    const other = render(<Page url="/memory" />);
    expect(scroller().scrollTop).toBe(0);
    other.unmount();

    render(<Page url="/memory?q=tabs" />);
    expect(scroller().scrollTop).toBe(420);
  });

  it("waits for the rows, and a page left before they came keeps the stored place", () => {
    const first = render(<Page url="/memory" />);
    scrollTo(300);
    first.unmount();

    const hasty = render(<Page url="/memory" ready={false} />);
    expect(scroller().scrollTop).toBe(0);
    hasty.unmount();

    const back = render(<Page url="/memory" ready={false} />);
    back.rerender(<Page url="/memory" ready />);
    expect(scroller().scrollTop).toBe(300);
  });
});
