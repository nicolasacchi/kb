import { describe, expect, it } from "vitest";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import { ordered } from "../hub/switchTestKit";
import { actOf, allAct, chipsOf, groupRows, headOf, inChip, leftOf, lineText, NO_PLACES, standOf, type BoxRow } from "./restartModel";
import { mkAt, mkClosed, mkRound } from "./restartTestKit";

const NOW = Date.UTC(2026, 0, 10, 12);
const at = (o: Partial<TermRestartRow>): TermRestartRow => mkAt("a", o);
const box = (rows: TermRestartRow[], cwd: (id: string) => string = () => "/w/p"): BoxRow[] => {
  const hub = new Map(ordered(rows.map((r) => mkClosed(r.id, { cwd: cwd(r.id) }))).map((r) => [r.term.id, r]));
  return rows.map((r) => ({ at: r, row: hub.get(r.id)! }));
};

describe("a row", () => {
  it.each<[string, Partial<TermRestartRow>, string, string, boolean]>([
    ["closed at work", { was: "working" }, "Was at work", "Reopen", false],
    ["closed with a question", { was: "asked" }, "Was asking you", "Reopen", false],
    ["closed with a command", { was: "command" }, "Had a command running", "Reopen", false],
    ["closed, over", { was: "finished" }, "Had finished", "Reopen", false],
    ["nobody can say", {}, "", "Reopen", false],
    ["in line", { was: "working", step: "queued" }, "Was at work", "In line", true],
    ["starting", { was: "working", step: "opening" }, "Was at work", "Opening", true],
    ["back, was at work", { was: "working", step: "open", go_on: true }, "Open again", "Go on", false],
    ["back, being told", { was: "working", step: "open", told: "queued" }, "Open again", "Go on", true],
    ["told", { was: "working", step: "open", told: "sent" }, "Went on", "Open", false],
    ["went on by itself", { was: "working", step: "open", went_on: true }, "Went on", "Open", false],
    ["not told", { was: "working", step: "open", told: "unsure" }, "Not sent: look here", "Open", false],
    ["back with its question", { was: "asked", step: "open" }, "Open, waits for you", "Open", false],
    ["back, was over", { was: "finished", step: "open" }, "Open again", "Open", false],
    ["no folder", { step: "failed", why: "folder" }, "The folder is gone", "Read", false],
    ["it runs elsewhere, maybe not for long", { step: "failed", why: "elsewhere" }, "It runs in another terminal", "Reopen", false],
    ["open, and over again", { was: "working", step: "failed", why: "ended" }, "It ended again", "Reopen", false],
    ["its program ended", { step: "failed", why: "program" }, "Its program did not start", "Reopen", false],
  ])("%s", (_name, o, word, label, disabled) => {
    expect(standOf(at(o), NOW).word).toBe(word);
    const act = actOf(at(o), "s-a");
    expect([act.label, act.disabled]).toEqual([label, disabled]);
  });

  it("one that cannot come back and has no session leads to its own page", () => {
    expect(actOf(at({ step: "failed", why: "session" }), null)).toMatchObject({ kind: "open", label: "Open" });
  });

  it("says one thing, the tool with what it was for", () => {
    expect(lineText(at({ line: { kind: "tool", tool: "Read", text: "notes.log" } }))).toBe("Read: notes.log");
    expect(lineText(at({ line: { kind: "asks", text: "Keep the filters?" } }))).toBe("Keep the filters?");
    expect(lineText(at({}))).toBe("");
  });
});

describe("the button for all", () => {
  const rows = box([
    mkAt("a", { was: "working" }),
    mkAt("b", { was: "asked" }),
    mkAt("c", { was: "finished", step: "open" }),
    mkAt("d", { was: "command", step: "open", go_on: true }),
  ]);
  const round = mkRound(rows.map((r) => r.at));

  it("counts only what is left, and only what he sees", () => {
    expect(allAct(round, rows, false, null)).toEqual({ kind: "reopen", label: "Reopen all (2)", ids: ["a", "b"] });
    const asked = rows.filter((r) => inChip(r, "asked"));
    expect(allAct(round, asked, true, null)).toEqual({ kind: "reopen", label: "Reopen these (1)", ids: ["b"] });
    expect(allAct(round, rows, false, new Set(["b", "c"]))).toEqual({ kind: "reopen", label: "Reopen chosen (1)", ids: ["b"] });
    // Chosen, and then hidden by a filter: it is not started.
    expect(allAct(round, asked, true, new Set(["a"]))).toMatchObject({ kind: "none", ids: [] });
  });

  it("becomes Go on, then Done; a question is never told to go on", () => {
    const open = rows.map((r) => ({ ...r, at: { ...r.at, step: "open" as const, go_on: r.at.was === "working" || r.at.was === "command" } }));
    expect(allAct(round, open, false, null)).toEqual({ kind: "go-on", label: "Go on (2)", ids: ["a", "d"] });
    const told = open.map((r) => ({ ...r, at: { ...r.at, go_on: false } }));
    expect(allAct(round, told, false, null)).toMatchObject({ kind: "done", label: "Done" });
    expect(allAct(round, told, true, null)).toMatchObject({ kind: "none", label: "Nothing left here" });
  });

  it("takes no press while the line runs", () => {
    expect(allAct({ ...round, run: { n: 2, of: 9 } }, rows, false, null)).toEqual({ kind: "wait", label: "Reopening 2 of 9", ids: [] });
  });
});

describe("the head", () => {
  const rows = box([mkAt("a", { was: "working" }), mkAt("b", { was: "asked" })]);
  const head = (o: Parameters<typeof mkRound>[1], of = rows, free: number | null = 21 * 1024 ** 3) => headOf(mkRound(of.map((r) => r.at), o), of, free, NOW);

  it("says how the machine stopped, and memory only as far as it is known", () => {
    expect(head({}).title).toBe("2 terminals were open");
    expect(head({ stopped_unix: NOW / 1000 - 60 }).when).toMatch(/^Switched off today, \d\d:\d\d, in order\.$/);
    expect(head({ seen_unix: NOW / 1000 - 60, started_unix: NOW / 1000 }).when).toMatch(/^Stopped without warning, about today, \d\d:\d\d\. On again today, \d\d:\d\d\.$/);
    expect(head({ logout: true, seen_unix: NOW / 1000 - 60, started_unix: NOW / 1000 }).when).toMatch(/^You logged out, about today, \d\d:\d\d\. Logged in again today, \d\d:\d\d\.$/);
    expect(head({}).memory).toBe("Memory: 21 GB free.");
    expect(head({ mem_bytes: 2 * 1024 ** 3 }).memory).toBe("Memory: 21 GB free. These 2 used about 2 GB.");
    expect(head({}, rows, null).memory).toBe("");
  });

  it("says where things stand", () => {
    expect(head({}).say).toBe("The conversations are all there.");
    expect(head({ hold: "unfinished" }).say).toBe("Reopening did not finish last time. Reopen them one at a time.");
    expect(head({ low: true }).say).toBe("Stopped: memory is short. 2 left.");
    const back = box([
      mkAt("a", { was: "working", step: "open", told: "sent" }),
      mkAt("b", { was: "asked", step: "open" }),
      mkAt("c", { was: "working", step: "open", go_on: true }),
      mkAt("d", { step: "failed", why: "folder" }),
    ]);
    expect(head({}, back).title).toBe("3 of 4 are open again");
    expect(head({}, back).say).toBe("1 went on. 1 can go on. 1 waits for you. 1 did not reopen.");
    expect(head({}, box([mkAt("a", { step: "failed", why: "ended" })])).say).toBe("1 ended again.");
  });

  it("leaves out a filter with nothing in it, and names what nobody can say", () => {
    expect(chipsOf(box([mkAt("a", { was: "working" }), mkAt("b")])).map((c) => `${c.label} ${c.n}`)).toEqual(["All 2", "Was at work 1", "Not known 1"]);
    expect(leftOf(rows)).toBe(2);
  });
});

describe("the order", () => {
  const cwd = (id: string): string => (id === "z" ? "/w/new" : "/w/old");
  const rows = box([mkAt("a"), mkAt("b"), mkAt("z")], cwd);

  it("does not move when a terminal is back, and this window's rows stand first", () => {
    const first = groupRows(rows, new Set(), NO_PLACES);
    const ids = first.groups.flatMap((g) => g.rows.map((r) => r.at.id));
    const later = rows.map((r) => (r.at.id === ids[2] ? { at: { ...r.at, step: "open" as const }, row: { ...r.row, term: { ...r.row.term, started_unix: 9_999_999 } } } : r));
    expect(groupRows(later, new Set(), first.held).groups.flatMap((g) => g.rows.map((r) => r.at.id))).toEqual(ids);
    expect(groupRows(rows, new Set(["a"]), NO_PLACES).groups[0].name).toBe("old");
  });
});
