// @vitest-environment jsdom
//
// Review changes in the address of a window that is about one project: over its own terminal it is one more word of the
// same address, and every word survives the way there and back.
import { afterEach, describe, expect, it, vi } from "vitest";
import { withAgent, withoutAgent } from "../agents/agentLarge";
import { keepScope } from "../hub/scopeHere";
import { parseHubUrl } from "../hub/termHub";
import { panesOf } from "../split/splitModel";
import { withoutLayer } from "../layerUrl";
import { changesOf, closeChanges, openChanges } from "./changesUrl";

const at = (url: string, state: unknown = null) => {
  const [pathname, search = ""] = url.split("?");
  return { pathname, search: search === "" ? "" : `?${search}`, state };
};

afterEach(() => keepScope("/terminals", ""));

describe("the changes over the page of a terminal", () => {
  it.each(["/terminals/a", "/terminals/a?project=my+app", "/terminals/a?group=g_0123456789ab", "/terminals/a?project=kb&beside=b"])("opens over %s and closes to it", (url) => {
    const here = at(url);
    keepScope(here.pathname, here.search);
    const navigate = vi.fn();
    openChanges(navigate, here, "a");
    const [to, opts] = navigate.mock.calls[0] as [string, { state: { changesOver?: boolean } }];
    // An entry over its own page: closing goes back.
    expect(opts.state.changesOver).toBe(true);
    const there = at(to);
    expect(changesOf(there.search)).toBe("a");
    expect(parseHubUrl(there.pathname, there.search).scope).toEqual(parseHubUrl(here.pathname, here.search).scope);
    expect(new URLSearchParams(withoutLayer(there.search)).toString()).toBe(new URLSearchParams(here.search).toString());
    // Loaded at that address: the word goes, the rest stays.
    navigate.mockClear();
    closeChanges(navigate, there);
    expect(new URLSearchParams((navigate.mock.calls[0] as [{ search: string }])[0].search).toString()).toBe(new URLSearchParams(here.search).toString());
  });

  it("from another page it goes to the terminal with what the window is about", () => {
    keepScope("/terminals", "?project=kb");
    const navigate = vi.fn();
    openChanges(navigate, at("/sessions"), "a");
    expect(navigate.mock.calls[0][0]).toBe("/terminals/a?project=kb&changes=a");
  });

  it("the large view of an agent keeps every other word", () => {
    const search = "?project=kb&beside=b";
    const large = withAgent(search, { termId: "a", run: undefined, agent: "x1" });
    expect(parseHubUrl("/terminals/a", large).scope).toEqual({ project: "kb" });
    expect(panesOf("a", large, () => true)?.ids).toEqual(["a", "b"]);
    expect(new URLSearchParams(withoutAgent(large)).toString()).toBe("project=kb&beside=b");
  });
});
