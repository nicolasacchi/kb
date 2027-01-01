// @vitest-environment jsdom
//
// WINDOWS (#33): what a page shows comes from its address; what the tab remembers only builds links.
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Link, MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import WindowEntry from "../../components/WindowEntry";
import { keepScope, resetScopeForTest, scopeHere, scopeKey, useScope } from "./scopeHere";
import { buildHubUrl } from "./termHub";

const G = "g_0123456789ab";

/** As the app: the address is kept while it renders, before anything that makes a link. */
function Page() {
  const { pathname, search, state } = useLocation();
  keepScope(pathname, search);
  return (
    <>
      <Shown />
      <Link to={buildHubUrl({ id: "t1" })}>terminal</Link>
      <Link to="/sessions">sessions</Link>
      <Link to="/terminals">everything</Link>
      <p data-testid="where" data-state={JSON.stringify(state)}>{pathname + search}</p>
      <Routes>
        <Route path="/w/p/:project" element={<WindowEntry />} />
        <Route path="/w/g/:group" element={<WindowEntry />} />
        <Route path="*" element={null} />
      </Routes>
    </>
  );
}
function Shown() {
  return <p data-testid="shown">{scopeKey(useScope())}</p>;
}
const mount = (...at: string[]) => render(<MemoryRouter initialEntries={at}><Page /></MemoryRouter>);
const shown = () => screen.getByTestId("shown").textContent;
const link = () => screen.getByRole("link", { name: "terminal" }).getAttribute("href");
const where = () => screen.getByTestId("where").textContent;

beforeEach(() => resetScopeForTest());
afterEach(() => {
  cleanup();
  resetScopeForTest();
});

describe("what a window is about", () => {
  it("a page that names no choice shows everything, and its links lead back to the one of before", () => {
    mount("/terminals?project=kb");
    expect([shown(), link()]).toEqual(["project:kb", "/terminals/t1?project=kb"]);
    fireEvent.click(screen.getByRole("link", { name: "sessions" }));
    expect([shown(), link()]).toEqual(["", "/terminals/t1?project=kb"]);
    fireEvent.click(screen.getByRole("link", { name: "terminal" }));
    expect(shown()).toBe("project:kb");
  });

  it("the page of the terminals that names none is a window of everything, also when the tab remembers one", () => {
    keepScope("/terminals", "?project=kb");
    mount("/terminals");
    expect([shown(), link(), scopeHere()]).toEqual(["", "/terminals/t1", null]);
  });

  it("the pages about several terminals leave it as it is", () => {
    keepScope("/terminals/t1", `?group=${G}`);
    for (const p of ["/terminals/_review", "/terminals/_ideas", "/terminals/_compare", "/search"]) keepScope(p, "");
    expect(scopeHere()).toEqual({ group: G });
  });

  it("outlives a reload in this tab only", () => {
    keepScope("/terminals", "?project=kb");
    resetScopeForTest(false);
    expect(scopeHere()).toEqual({ project: "kb" });
    expect(Object.keys(window.localStorage)).toEqual([]);
    window.sessionStorage.setItem("kb.term.scope", "project:a/b");
    resetScopeForTest(false);
    expect(scopeHere()).toBeNull();
  });
});

describe("the entry address", () => {
  it.each([
    ["/w/p/kb", "/terminals?project=kb"],
    ["/w/p/my%20site.it", "/terminals?project=my+site.it"],
    [`/w/g/${G}`, `/terminals?group=${G}`],
    ["/w/p/kb?launch=1&from=t1", "/terminals?project=kb&launch=1&from=t1"],
    ["/w/p/kb?needs=1", "/terminals?project=kb&needs=1"],
    ["/w/g/nothing", "/terminals"],
  ])("%s goes on at %s", (from, to) => {
    // Another choice was open in this tab: the address decides.
    keepScope("/terminals", "?project=before");
    mount(from);
    expect(where()).toBe(to);
  });
});
