// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { installMemStorage } from "../lib/memStorage.testutil";
import { useScrollRestoration } from "./useScrollRestoration";

function Page({ url, ready = true }: { url: string; ready?: boolean }) {
  const ref = useRef<HTMLDivElement | null>(null);
  useScrollRestoration(url, [], { ref, ready });
  return <div ref={ref} data-testid="scroller" />;
}

const scroller = () => screen.getByTestId("scroller");
function scrollTo(px: number) {
  scroller().scrollTop = px;
  fireEvent.scroll(scroller());
}

beforeEach(() => void installMemStorage());
afterEach(cleanup);

describe("useScrollRestoration with an element that scrolls instead of the page", () => {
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

  it("a visit that never scrolls does not overwrite the stored place, nor the page's own", () => {
    sessionStorage.setItem("kb:scroll:/memory", "700");
    render(<Page url="/memory" />).unmount();
    expect(sessionStorage.getItem("kb:scroll:/memory")).toBe("700");
    expect(sessionStorage.getItem("kb:scroll-in:/memory")).toBeNull();
  });

  it("keeps the place under a new address when the filter changes and the list stays where it is", () => {
    const page = render(<Page url="/memory" />);
    scrollTo(240);
    page.rerender(<Page url="/memory?q=tabs" />);
    page.unmount();
    expect(sessionStorage.getItem("kb:scroll-in:/memory?q=tabs")).toBe("240");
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
