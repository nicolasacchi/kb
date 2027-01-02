// @vitest-environment jsdom
// Links that leave an installed app: which address hands one to the other browser, and when.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { goForTest, intentFor, leaveApp, linksOut, otherBrowser, setLinksOut, startLinksOut } from "./linksOut";
import { openExternal, openInApp } from "./links";
import LinksOutSetting from "./phone/LinksOutSetting";

const FOX = "Mozilla/5.0 (Android 15; Mobile; rv:150.0) Gecko/150.0 Firefox/150.0";
const CHROME = "Mozilla/5.0 (Linux; Android 15) Chrome/150.0 Mobile Safari/537.36";
const DESK = "Mozilla/5.0 (X11; Linux x86_64; rv:150.0) Gecko/20100101 Firefox/150.0";

const as = (userAgent: string, app: boolean): void => {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(userAgent);
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: app && query.includes("standalone"), addEventListener: () => {}, removeEventListener: () => {} }));
};
const to = vi.fn();

beforeEach(() => {
  window.localStorage.clear();
  window.sessionStorage.clear();
  to.mockClear();
  goForTest.to = to;
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("the address", () => {
  it("names the other browser and keeps a query and a fragment", () => {
    expect(intentFor("https://a.dev/x?b=1#c", otherBrowser(FOX)!)).toBe(
      "intent://a.dev/x?b=1#c#Intent;scheme=https;action=android.intent.action.VIEW;package=com.android.chrome;end",
    );
    expect(intentFor("http://a.dev/", otherBrowser(CHROME)!)).toContain("#Intent;scheme=http;action=android.intent.action.VIEW;package=org.mozilla.firefox;end");
    expect(intentFor("/sessions/x", otherBrowser(FOX)!)).toContain(`intent://${window.location.host}/sessions/x#Intent;`);
    for (const bad of ["javascript:alert(1)", "file:///etc/passwd", "https://"]) expect(intentFor(bad, otherBrowser(FOX)!)).toBeNull();
    expect(otherBrowser(DESK)).toBeNull();
  });
});

describe("a link", () => {
  it.each([
    ["the app, chosen", FOX, true, true, true],
    ["the app, not chosen", FOX, true, false, false],
    ["a tab of the browser", FOX, false, true, false],
    ["a computer", DESK, true, true, false],
  ])("in %s", (_where, agent, app, chosen, leaves) => {
    as(agent, app);
    setLinksOut(chosen);
    expect(leaveApp("https://a.dev/x")).toBe(leaves);
    expect(to).toHaveBeenCalledTimes(leaves ? 1 : 0);
  });

  it("of the terminal goes there instead of a new tab", () => {
    as(FOX, true);
    setLinksOut(true);
    const open = vi.fn();
    openExternal("https://a.dev/x", { open });
    window.sessionStorage.clear();
    openInApp("/sessions/x", { open });
    openExternal("javascript:alert(1)", { open });
    openInApp("//evil", { open });
    expect(open).not.toHaveBeenCalled();
    expect(to).toHaveBeenCalledTimes(2);
  });

  it("of a page does too, except one the page handles itself, a download and one without a new tab", () => {
    as(FOX, true);
    setLinksOut(true);
    startLinksOut();
    render(
      <>
        <a href="https://a.dev/1" target="_blank" rel="noreferrer"><b>out</b></a>
        <a href="https://a.dev/2" target="_blank" rel="noreferrer" onClick={(e) => e.preventDefault()}>own</a>
        <a href="https://a.dev/3" target="_blank" rel="noreferrer" download>file</a>
        <a href="#here">here</a>
      </>,
    );
    expect(fireEvent.click(screen.getByText("out"))).toBe(false);
    for (const other of ["own", "file", "here"]) fireEvent.click(screen.getByText(other));
    expect(to.mock.calls.map((c) => c[0])).toEqual([expect.stringContaining("intent://a.dev/1#Intent;")]);
  });
});

describe("when the browser did not take the last one", () => {
  const MIN = 60_000;
  const hide = (): void => {
    vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
  };
  it("the next ones open as without the choice, for an hour", () => {
    as(FOX, true);
    setLinksOut(true);
    const t = Date.now();
    expect([leaveApp("https://a.dev/1", t), leaveApp("https://a.dev/2", t + 5 * MIN), leaveApp("https://a.dev/3", t + 62 * MIN)]).toEqual([true, false, true]);
  });
  it("one that left the app is no refusal; only two right after each other are kept apart", () => {
    as(FOX, true);
    setLinksOut(true);
    startLinksOut();
    const t = Date.now();
    expect(leaveApp("https://a.dev/1", t)).toBe(true);
    hide();
    expect([leaveApp("https://a.dev/2", t + 1000), leaveApp("https://a.dev/3", t + 10_000)]).toEqual([false, true]);
  });
});

describe("the setting", () => {
  it("is there on Android only, names the other browser, and is off at first", () => {
    as(DESK, false);
    const desk = render(<LinksOutSetting />);
    expect(desk.container.innerHTML).toBe("");
    desk.unmount();
    as(CHROME, true);
    render(<LinksOutSetting />);
    const box = screen.getByRole("checkbox", { name: "In the app on this phone, open links in Firefox" }) as HTMLInputElement;
    expect(box.checked).toBe(false);
    fireEvent.click(box);
    expect([box.checked, linksOut()]).toEqual([true, true]);
    fireEvent.click(box);
    expect([box.checked, linksOut()]).toEqual([false, false]);
  });
});
