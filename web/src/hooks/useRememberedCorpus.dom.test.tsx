// @vitest-environment jsdom
// The two effects together, in the order the app runs them: remember the corpus
// that was chosen, and open it again on a bare "/" (#33).
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter, useLocation, useNavigate } from "react-router-dom";
import { loadLastKb, loadRecentKbs, rememberKb } from "../api/prefs";
import type { CorpusRow } from "../lib/corpora";
import { useRememberedCorpus } from "./useRememberedCorpus";

const LIST: CorpusRow[] = [
  { name: "canon", kind: "documents" },
  { name: "mem", kind: "memory", memory_scope: "global" },
  { name: "nocode", kind: "documents" },
];
const h = vi.hoisted(() => ({ kbs: undefined as unknown }));
vi.mock("./useKbs", () => ({ useKbs: () => ({ data: h.kbs }) }));

let go: (to: string) => void;
function App() {
  useRememberedCorpus();
  const { pathname, search } = useLocation();
  go = useNavigate();
  return <output data-testid="where">{pathname + search}</output>;
}
const tree = (at: string) => (
  <MemoryRouter initialEntries={[at]}>
    <App />
  </MemoryRouter>
);
const where = () => screen.getByTestId("where").textContent;

beforeEach(() => {
  h.kbs = LIST;
  window.localStorage.clear();
});
afterEach(cleanup);

describe("useRememberedCorpus", () => {
  it("a bare / opens the corpus used last, and does not forget it on the way", () => {
    rememberKb("nocode");
    render(tree("/"));
    expect(where()).toBe("/?kb=nocode");
    expect(loadLastKb()).toBe("nocode");
  });

  it("waits for the list of corpora", () => {
    rememberKb("nocode");
    h.kbs = undefined;
    const r = render(tree("/"));
    expect(where()).toBe("/");
    h.kbs = LIST;
    r.rerender(tree("/"));
    expect(where()).toBe("/?kb=nocode");
  });

  it("a memory corpus on record, or one that is gone, leaves / alone", () => {
    for (const kb of ["mem", "gone"]) {
      rememberKb(kb);
      render(tree("/"));
      expect(where(), kb).toBe("/");
      cleanup();
    }
  });

  it("leaves an address with a view alone", () => {
    rememberKb("nocode");
    render(tree("/?view=list"));
    expect(where()).toBe("/?view=list");
  });

  it("remembers a corpus in the address: ?kb=, an open document", () => {
    render(tree("/?kb=nocode"));
    expect(loadLastKb()).toBe("nocode");
    act(() => go("/a/canon/x.html"));
    expect(loadLastKb()).toBe("canon");
    expect(loadRecentKbs()).toEqual(["canon", "nocode"]);
  });

  it("a page that names no corpus changes nothing", () => {
    rememberKb("nocode");
    render(tree("/terminals"));
    act(() => go("/"));
    expect(where()).toBe("/");
    expect(loadLastKb()).toBe("nocode");
    expect(loadRecentKbs()).toEqual(["nocode"]);
  });

  it("never remembers a memory corpus or an unknown name", () => {
    rememberKb("nocode");
    for (const at of ["/?kb=mem", "/a/mem/x.html", "/?kb=gone"]) {
      render(tree(at));
      expect(loadLastKb(), at).toBe("nocode");
      expect(loadRecentKbs(), at).toEqual(["nocode"]);
      cleanup();
    }
  });
});
