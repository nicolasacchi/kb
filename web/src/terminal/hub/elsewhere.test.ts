// ELSEWHERE — which running sessions are in no terminal of kb. The daemon says where one runs (`place`); a missing
// answer puts it in no list.
import { describe, expect, it } from "vitest";
import type { LiveState } from "../../api/generated/LiveState";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { RunPlace } from "../../api/generated/RunPlace";
import {
  blockedElsewhereCount,
  busyPlaces,
  elsewhereRows,
  filterLive,
  helperRows,
  liveName,
  liveProject,
  stillRuns,
} from "./elsewhere";

const live = (sid: string, o: Partial<LiveStatusRow> = {}): LiveStatusRow => ({
  session_id: sid,
  harness: "claude",
  holder: "agent",
  state: "working",
  source: "hook",
  confidence: "observed",
  since_unix: 100,
  since_secs: 1,
  resume: "",
  blocked: false,
  place: "outside",
  ...o,
});
const ids = (rows: readonly LiveStatusRow[]) => rows.map((r) => r.session_id);

const STATES: readonly LiveState[] = ["working", "stalled", "waiting", "cold", "finished", "presumed_ended"];
const PLACES: (RunPlace | undefined)[] = ["outside", "inside", "terminal", undefined];

describe("which list a session is in", () => {
  // The daemon asks which program holds the session: how long it has been silent, or that kb started since, says nothing.
  for (const state of STATES) {
    for (const place of PLACES) {
      for (const harness of ["claude", "omp"]) {
        it(`${harness}, ${state}, ${place ?? "no place"}`, () => {
          const row = live("s", { state, place, harness });
          expect(ids(elsewhereRows([row], []))).toEqual(place === "outside" ? ["s"] : []);
          expect(ids(helperRows([row], []))).toEqual(place === "inside" ? ["s"] : []);
        });
      }
    }
  }

  it("a session kb knows from its saved copy alone runs where the daemon says", () => {
    const row = live("s", { source: "capture", state: "presumed_ended" });
    expect(ids(elsewhereRows([row], []))).toEqual(["s"]);
    expect(ids(helperRows([{ ...row, place: "inside" }], []))).toEqual(["s"]);
    expect(elsewhereRows([{ ...row, place: undefined }], [])).toEqual([]);
  });

  it.each([
    ["running", {}],
    ["ended", { pane_dead: true, ended: {} }],
    ["not answering", { stale: true }],
  ])("a session on the row of a terminal that is %s is in neither list", (_name, o) => {
    const terms = [{ session_id: "a", ...o }];
    const rows = [live("a"), live("b"), live("a", { place: "inside" })];
    expect(ids(elsewhereRows(rows, terms))).toEqual(["b"]);
    expect(helperRows(rows, terms)).toEqual([]);
  });

  it("a terminal with no session takes nothing away", () => {
    expect(ids(elsewhereRows([live("a")], [{ session_id: null }]))).toEqual(["a"]);
  });
});

describe("the order", () => {
  it("who asks, then working, stalled, idle; the newest first in each", () => {
    const rows = [
      live("idle", { state: "waiting", since_unix: 900 }),
      live("quiet", { state: "stalled", since_unix: 800 }),
      live("old", { since_unix: 10 }),
      live("new", { since_unix: 20 }),
      live("asks", { blocked: true, since_unix: 1 }),
    ];
    expect(ids(elsewhereRows(rows, []))).toEqual(["asks", "new", "old", "quiet", "idle"]);
    expect(ids(elsewhereRows([...rows].reverse(), []))).toEqual(["asks", "new", "old", "quiet", "idle"]);
  });
});

describe("what waits for the operator", () => {
  const rows = [
    live("out", { blocked: true }),
    live("in", { blocked: true, place: "inside" }),
    live("mine", { blocked: true }),
    live("unknown", { blocked: true, place: undefined }),
    live("calm"),
  ];

  it("counts both lists, no session of a terminal, none whose place is not known", () => {
    expect(blockedElsewhereCount(rows, [{ session_id: "mine" }])).toBe(2);
    expect(blockedElsewhereCount([], [])).toBe(0);
  });

  it("does not count a snoozed one, which stays in its list", () => {
    expect(blockedElsewhereCount(rows, [{ session_id: "mine" }], new Map([["out", {}]]))).toBe(1);
    expect(ids(elsewhereRows(rows, [{ session_id: "mine" }]))).toContain("out");
  });
});

describe("where a session is busy", () => {
  it("is outside, inside, or not said", () => {
    const rows = [
      live("out"),
      live("in", { place: "inside" }),
      live("mine", { place: "terminal" }),
      live("unknown", { place: undefined }),
      live("night", { state: "presumed_ended", since_unix: 50 }),
      live("saved", { source: "capture", since_unix: 40 }),
    ];
    expect([...busyPlaces(rows, [])]).toEqual([
      ["out", "outside"],
      ["saved", "outside"],
      ["night", "outside"],
      ["in", "inside"],
    ]);
  });

  it("and why it is not started there, in the words of the daemon", () => {
    expect(stillRuns("outside")).toBe("It still runs outside kb. End it there first.");
    expect(stillRuns("inside")).toBe("It still runs in one of your terminals. End it there first.");
  });
});

describe("the words and the filters", () => {
  it("the name is the daemon's, then the title, then the start of the id", () => {
    expect(liveName(live("0123456789", { name: " Plan ", title: "T" }))).toBe("Plan");
    expect(liveName(live("0123456789", { name: " ", title: "T" }))).toBe("T");
    expect(liveName(live("0123456789"))).toBe("01234567");
  });

  it("the project is the daemon's, then the folder, else none", () => {
    expect(liveProject(live("s", { project: "alpha", cwd: "/w/alpha-copy" }))).toBe("alpha");
    expect(liveProject(live("s", { cwd: "/w/beta" }))).toBe("beta");
    expect(liveProject(live("s"))).toBeNull();
  });

  it("project (by its name or its folder), tool and who asks", () => {
    const rows = [
      live("a", { project: "alpha", cwd: "/w/alpha-copy" }),
      live("b", { cwd: "/w/beta", harness: "omp", blocked: true }),
    ];
    const f = { harness: null, needs: false };
    expect(ids(filterLive(rows, f))).toEqual(["a", "b"]);
    expect(ids(filterLive(rows, f, { project: "alpha" }))).toEqual(["a"]);
    expect(ids(filterLive(rows, f, { project: "alpha-copy" }))).toEqual(["a"]);
    expect(ids(filterLive(rows, { ...f, harness: "omp" }))).toEqual(["b"]);
    // No session outside kb is in a named group.
    expect(filterLive(rows, f, { group: "g_0123456789ab" })).toEqual([]);
    expect(ids(filterLive(rows, { ...f, needs: true }))).toEqual(["b"]);
  });
});
