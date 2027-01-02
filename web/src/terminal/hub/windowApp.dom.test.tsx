// @vitest-environment jsdom
//
// WINDOWS: a group or project as an app of its own on a phone: its addresses, its entry in the menus and the line that
// says how. That the browser takes it for an app is in tests/e2e/spa-terminals-phone-app.spec.ts.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { BrowserRouter, Link, useLocation } from "react-router-dom";
import { toast } from "../../lib/toast";
import { yours } from "../push/PushHost";
import { GROUPS_KEY } from "../groups/groupsApi";
import { notePlaces } from "../notify/places";
import { PhoneAppNote, PhoneItem, phoneEntries } from "./PutOnPhone";
import { appBase, appScope, keepScope, resetScopeForTest, routePath, scopeKey, useScope } from "./scopeHere";
import { UNPLACED_PROJECT, buildHubUrl } from "./termHub";
import { APPS_CACHE, APPS_URL, noteApp, runsAsApp, startWindowApp, windowAppHref } from "./windowApp";

const G = "g_0123456789ab";
const at = (path: string, state: unknown = null): void => window.history.replaceState(state, "", path);
const display = (app: boolean): void => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: app && query.includes("standalone"), addEventListener: () => {}, removeEventListener: () => {} }));
};

beforeEach(() => {
  resetScopeForTest();
  display(false);
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  at("/");
  resetScopeForTest();
});

describe("the address of an app", () => {
  it.each([
    [`/w/g/${G}/terminals/t1`, `/w/g/${G}/`, `group:${G}`, "/terminals/t1"],
    ["/w/p/my%20site.it/a/notes/x.html", "/w/p/my%20site.it/", "project:my site.it", "/a/notes/x.html"],
    // The way in to kb itself, and addresses that name nothing.
    [`/w/g/${G}`, "/", "", `/w/g/${G}`],
    ["/w/g/nothing/terminals", "/", "", "/w/g/nothing/terminals"],
    ["/w/p/%zz/terminals", "/", "", "/w/p/%zz/terminals"],
    ["/terminals/t1", "/", "", "/terminals/t1"],
  ])("%s", (path, base, scope, route) => {
    at(path);
    expect([appBase(), scopeKey(appScope()), routePath()]).toEqual([base, scope, route]);
  });

  it("starts at its terminals, encoded as the daemon does it, and there is none for what is no name", () => {
    expect(windowAppHref({ group: G })).toBe(`/w/g/${G}/terminals`);
    expect(windowAppHref({ project: "my site (2)!" })).toBe("/w/p/my%20site%20%282%29%21/terminals");
    for (const project of ["/", ".", "..", "", UNPLACED_PROJECT]) expect(windowAppHref({ project })).toBeNull();
  });

  it("typed without a page goes to the terminals, and the Library in the app stays where it is", () => {
    at(`/w/g/${G}/`);
    startWindowApp();
    expect(window.location.pathname).toBe(`/w/g/${G}/terminals`);
    at(`/w/g/${G}/`, { key: "x" });
    startWindowApp();
    expect(window.location.pathname).toBe(`/w/g/${G}/`);
  });
});

describe("what the service worker is told", () => {
  it("is each window that runs as an app, and not one that did not for two months", async () => {
    const files = new Map<string, string>();
    vi.stubGlobal("caches", {
      open: async (name: string) => ({
        match: async (url: string) => (files.has(name + url) ? new Response(files.get(name + url)) : undefined),
        put: async (url: string, r: Response) => void files.set(name + url, await r.text()),
      }),
    });
    const kept = (): unknown => JSON.parse(files.get(APPS_CACHE + APPS_URL) ?? "null");
    const day = 24 * 60 * 60 * 1000;
    at(`/w/g/${G}/terminals`);
    await noteApp(day);
    expect(kept()).toBeNull();
    display(true);
    await noteApp(day);
    at("/w/p/my%20site/terminals");
    await noteApp(2 * day);
    const site = { base: "/w/p/my%20site/", at: 2 * day };
    expect(kept()).toEqual({ [`group:${G}`]: { base: `/w/g/${G}/`, at: day }, "project:my site": site });
    await noteApp(62 * day - 1);
    expect(kept()).toEqual({ "project:my site": { ...site, at: 62 * day - 1 } });
    at("/terminals");
    await noteApp(200 * day);
    expect(Object.keys(kept() as object)).toEqual(["project:my site"]);
  });
});

describe("inside it", () => {
  function Page() {
    const { pathname, search } = useLocation();
    keepScope(pathname, search);
    return (
      <>
        <p data-testid="shown">{`${pathname} ${scopeKey(useScope())}`}</p>
        <Link to={buildHubUrl({ id: "t1" })}>terminal</Link>
        <Link to={buildHubUrl({ scope: null })}>all</Link>
        <Link to="/">library</Link>
        <Link to="/a/notes/x.html">document</Link>
      </>
    );
  }

  it("every page shows its group, and every link stays under its path", () => {
    at(`/w/g/${G}/terminals`);
    render(
      <BrowserRouter basename={appBase()}>
        <Page />
      </BrowserRouter>,
    );
    const shown = () => screen.getByTestId("shown").textContent;
    const href = (name: string) => screen.getByRole("link", { name }).getAttribute("href");
    expect(shown()).toBe(`/terminals group:${G}`);
    expect(href("library")).toBe(`/w/g/${G}/`);
    expect(href("document")).toBe(`/w/g/${G}/a/notes/x.html`);
    fireEvent.click(screen.getByRole("link", { name: "document" }));
    fireEvent.click(screen.getByRole("link", { name: "terminal" }));
    expect(shown()).toBe(`/terminals/t1 group:${G}`);
    expect(window.location.pathname).toBe(`/w/g/${G}/terminals/t1`);
    fireEvent.click(screen.getByRole("link", { name: "all" }));
    expect(shown()).toBe(`/terminals group:${G}`);
  });

  it("a message about a terminal of another group is not for it, also on a phone", () => {
    notePlaces([{ term: { id: "t1" }, project: "alpha", group: null }]);
    expect(yours("t1", { group: G }, false)?.fits).toBe(0);
    notePlaces([]);
  });
});

describe("the way to the phone", () => {
  const item = (qc = new QueryClient()) =>
    render(
      <QueryClientProvider client={qc}>
        <BrowserRouter basename={appBase()}>
          <PhoneItem leave={(then) => then()} />
        </BrowserRouter>
      </QueryClientProvider>,
    );
  const entries = (phone = true): string[] => phoneEntries({ group: G }, phone).map((e) => e.label);

  it("is offered on a phone, and not on a computer, in an app, or for no project", () => {
    expect(entries()).toEqual(["Put on the phone"]);
    expect(entries(false)).toEqual([]);
    expect(phoneEntries({ project: UNPLACED_PROJECT }, true)).toEqual([]);
    display(true);
    expect(runsAsApp()).toBe(true);
    expect(entries()).toEqual([]);
  });

  it("is in the menu of a page that is about one project or group, by name", () => {
    const shown = (path: string): string | null => {
      cleanup();
      at(path);
      item();
      return screen.queryByTestId("put-on-phone")?.textContent ?? null;
    };
    expect(shown("/terminals?project=alpha")).toBe("Put alpha on the phone");
    expect(shown(`/terminals?group=${G}`)).toBe("Put this group on the phone");
    expect(shown("/terminals")).toBeNull();
    display(true);
    expect(shown("/terminals?project=alpha")).toBeNull();
  });

  it("from the menu of the page too, a group that an agent made is kept first", async () => {
    at(`/w/g/${G}/terminals`);
    startWindowApp();
    const order: string[] = [];
    const offer = Object.assign(new Event("beforeinstallprompt", { cancelable: true }), { prompt: async () => void order.push("install") });
    act(() => void window.dispatchEvent(offer));
    vi.stubGlobal("fetch", async (_: string, init?: RequestInit) => {
      if (init?.method === "PATCH") order.push(String(init.body));
      return new Response(JSON.stringify({ rev: 2 }), { status: 200 });
    });
    const qc = new QueryClient();
    const group = { id: G, name: "Fonts", created_unix: 1, used_unix: 1, kept: false, heading: true, made_by: { by: "command", harness: "omp" } };
    qc.setQueryData(GROUPS_KEY, { rev: 1, groups: [group] });
    item(qc);
    fireEvent.click(screen.getByTestId("put-on-phone"));
    await waitFor(() => expect(order).toEqual(['{"keep":true}', "install"]));
  });

  // Before the next one: a page that was told "installed" keeps that.
  it("names the entry of Firefox there, and a press in the window says it again and loads nothing", () => {
    at(`/w/g/${G}/terminals`);
    vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue("Mozilla/5.0 (Android 15; Mobile; rv:150.0) Gecko/150.0 Firefox/150.0");
    const said = vi.spyOn(toast, "info").mockImplementation(() => undefined as never);
    render(<PhoneAppNote name="Fonts" />);
    expect(screen.getByTestId("phone-app-note").textContent).toBe("For an icon of Fonts: the menu of Firefox, Add app to Home screen (or Install).");
    phoneEntries({ group: G }, true)[0].onSelect();
    expect(said).toHaveBeenCalledWith("For the icon: the menu of Firefox, Add app to Home screen (or Install).");
    expect(window.location.pathname).toBe(`/w/g/${G}/terminals`);
  });

  it("says where to press until the browser offers it, then installs at a press", async () => {
    at(`/w/g/${G}/terminals`);
    startWindowApp();
    render(<PhoneAppNote name="Fonts" />);
    const note = () => screen.getByTestId("phone-app-note");
    expect(note().textContent).toContain("For an icon of Fonts: the menu of Chrome, Add to Home screen, Install.");

    const prompt = vi.fn(async () => undefined);
    const offer = Object.assign(new Event("beforeinstallprompt", { cancelable: true }), { prompt });
    act(() => void window.dispatchEvent(offer));
    expect(offer.defaultPrevented).toBe(true);
    fireEvent.click(screen.getByTestId("phone-app-install"));
    expect(prompt).toHaveBeenCalledOnce();
    // An offer can be used once.
    expect(screen.queryByTestId("phone-app-install")).toBeNull();

    act(() => void window.dispatchEvent(offer));
    act(() => phoneEntries({ group: G }, true)[0].onSelect());
    expect(prompt).toHaveBeenCalledTimes(2);
    act(() => void window.dispatchEvent(new Event("appinstalled")));
    expect(note().textContent).toBe("Fonts is on the phone. Open it from its icon.");
  });

  it("says nothing in kb itself, in the app, and for a group that is not there", () => {
    render(<PhoneAppNote name="Fonts" />);
    at(`/w/g/${G}/terminals`);
    render(<PhoneAppNote name={null} />);
    display(true);
    render(<PhoneAppNote name="Fonts" />);
    expect(screen.queryByTestId("phone-app-note")).toBeNull();
  });
});
