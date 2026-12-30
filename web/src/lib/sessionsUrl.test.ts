import { describe, expect, it } from "vitest";
import { formatSessionTurn, foundLineUrl, helperOf, helperTurnUrl, movedAddress, replayUrl, sessionsUrl, sessionTurnUrl, turnOfHash } from "./sessionsUrl";

describe("sessionTurnUrl", () => {
  it("names a turn in the hash, and turnOfHash reads exactly that back", () => {
    expect(sessionTurnUrl("s 1", "t-0a1b2c3d4e5f")).toBe("/sessions/s%201#t-0a1b2c3d4e5f");
    expect(sessionTurnUrl("s1", null)).toBe("/sessions/s1");
    expect(turnOfHash("#t-0a1b2c3d4e5f")).toBe("t-0a1b2c3d4e5f");
    for (const other of ["", "#", "#t-", "#sec-terminal", "#t-a&turn=end", "#xt-a"]) expect(turnOfHash(other), other).toBeNull();
  });
});

describe("foundLineUrl", () => {
  const turn = "t-0a1b2c3d4e5f";
  it("leads to the page that has the message, whichever search says where that is", () => {
    expect(foundLineUrl("s1", { turn })).toBe(`/sessions/s1#${turn}`);
    expect(foundLineUrl("s1", { turn: null })).toBe("/sessions/s1");
    expect(foundLineUrl("s1", { turn, session_id: "kid" })).toBe(`/sessions/kid#${turn}`);
    expect(foundLineUrl("s1", { turn, part: "s1-p02" })).toBe(`/sessions/s1-p02#${turn}`);
    expect(foundLineUrl("s1", { turn, helper_session: "kid" })).toBe(`/sessions/kid#${turn}`);
  });

  it("a helper without a page of its own is named in the address of its conversation", () => {
    const url = foundLineUrl("s 1", { turn, helper_agent: "a&1" });
    expect(url).toBe(`/sessions/s%201?agent=a%261#${turn}`);
    expect(helperOf(new URL(url, "http://x").search)).toBe("a&1");
    // One that a helper started: only the page of that helper has it.
    expect(foundLineUrl("s1", { turn, helper_agent: "a1", part: "kid" })).toBe(`/sessions/kid?agent=a1#${turn}`);
    expect(foundLineUrl("s1", { turn, helper_agent: "a1", session_id: "kid" })).toBe(`/sessions/kid?agent=a1#${turn}`);
    expect(helperTurnUrl("s1", "a1", null)).toBe("/sessions/s1?agent=a1");
    for (const none of ["", "?agent=", "?q=a1"]) expect(helperOf(none), none).toBeNull();
  });
});

describe("sessionsUrl", () => {
  it("leaves out what is as it is without it: 7 days, today, every project", () => {
    expect(sessionsUrl()).toBe("/sessions");
    expect(sessionsUrl({ days: 7, d: null, project: null, q: "" })).toBe("/sessions");
  });

  it("writes the rest, always in one order", () => {
    expect(sessionsUrl({ q: "reindex bug", project: "-w-alpha", d: "2026-05-01", days: 1 })).toBe(
      "/sessions?days=1&d=2026-05-01&project=-w-alpha&q=reindex+bug",
    );
  });

  it("carries a group beside the project and the words, and reads them back", () => {
    const to = sessionsUrl({ group: "g_0123456789ab", project: "-w-alpha", q: "reindex bug" });
    expect(to).toBe("/sessions?project=-w-alpha&q=reindex+bug&group=g_0123456789ab");
    const read = new URL(to, "http://x").searchParams;
    expect([read.get("group"), read.get("project"), read.get("q")]).toEqual(["g_0123456789ab", "-w-alpha", "reindex bug"]);
    expect(movedAddress("/sessions", "?group=g1")).toBeNull();
    expect(sessionsUrl({ group: null })).toBe("/sessions");
  });
});

describe("the addresses of the pages that were here before", () => {
  it.each([
    // The Day page.
    ["/day", "", "/sessions?days=1"],
    ["/day", "?d=2026-05-01", "/sessions?d=2026-05-01&days=1"],
    ["/day/", "", "/sessions?days=1"],
    // A session of the old list, alone or with the rest of its filters.
    ["/sessions", "?focus=s-1", "/sessions/s-1"],
    ["/sessions", "?kb=notes&project=alpha&focus=s%2F1&follow=1&tree=flat", "/sessions/s%2F1"],
    // Its folder filter: the last part of a folder is the project's name.
    ["/sessions", "?folder=%2Fw%2Falpha", "/sessions?project=alpha"],
    ["/sessions", "?folder=%2Fw%2Falpha%2F&q=rows", "/sessions?q=rows&project=alpha"],
    ["/sessions", "?folder=%2Fw%2Falpha&project=beta", "/sessions?project=beta"],
    ["/sessions", "?folder=", "/sessions"],
    // The terminal of an old notification.
    ["/sessions", "?term=abc234", "/terminals/abc234"],
    ["/sessions", "?focus=s-1&term=abc234", "/terminals/abc234"],
  ])("%s%s leads to %s", (pathname, search, to) => {
    expect(movedAddress(pathname, search)).toBe(to);
    // One step is enough: where it leads is not moved again.
    const [path, query] = to.split("?");
    expect(movedAddress(path, query === undefined ? "" : `?${query}`)).toBeNull();
  });

  it.each(["", "?days=1&d=2026-05-01", "?project=alpha&q=rows", "?view=threads&substance=routine&tree=flat", "?focus=", "?term=../x", "?kb=notes"])(
    "/sessions%s is the Worklog itself, and a parameter that nobody knows does nothing",
    (search) => {
      expect(movedAddress("/sessions", search)).toBeNull();
    },
  );
});

describe("the other builders", () => {
  it("replayUrl encodes kb and session id", () => {
    expect(replayUrl("kb", "sid-1")).toBe("/replay/kb/sid-1");
    expect(replayUrl("a b", "s/1")).toBe("/replay/a%20b/s%2F1");
  });

  it("formatSessionTurn stringifies N or passes through 'end'", () => {
    expect(formatSessionTurn(12)).toBe("12");
    expect(formatSessionTurn("end")).toBe("end");
  });
});
