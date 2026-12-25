// @vitest-environment jsdom
// The page scrolls in the shell's `.view`; the window never moves. What is remembered and put back is that offset.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";
import { useScrollRestoration } from "./useScrollRestoration";

function Page({ url }: { url: string }) {
  useScrollRestoration(url);
  return null;
}
const shell = (url: string | null) => (
  <main id="main">
    <section className="view">{url === null ? null : <Page url={url} />}</section>
  </main>
);
const view = () => document.querySelector<HTMLElement>(".view")!;

beforeEach(() => sessionStorage.clear());
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("useScrollRestoration", () => {
  it("remembers how far the page was scrolled, and puts it back when the same address opens again", async () => {
    vi.spyOn(HTMLElement.prototype, "scrollHeight", "get").mockReturnValue(5000);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(800);
    const r = render(shell("/?kb=docs"));
    view().scrollTop = 1240;
    fireEvent.scroll(view());
    r.rerender(shell(null));
    expect(sessionStorage.getItem("kb:scroll:/?kb=docs")).toBe("1240");
    r.unmount();

    render(shell("/?kb=docs"));
    await waitFor(() => expect(view().scrollTop).toBe(1240));
  });

  it("keeps the place of each address apart, and leaves one that was not scrolled alone", () => {
    const r = render(shell("/?kb=docs"));
    r.rerender(shell("/?kb=docs&tags=a"));
    view().scrollTop = 90;
    fireEvent.scroll(view());
    r.unmount();
    expect(sessionStorage.getItem("kb:scroll:/?kb=docs")).toBeNull();
    expect(sessionStorage.getItem("kb:scroll:/?kb=docs&tags=a")).toBe("90");
  });
});
