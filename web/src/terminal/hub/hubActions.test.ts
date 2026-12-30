import { describe, expect, it } from "vitest";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { TermRow } from "../../api/terms";
import { joinHub, type HubRow } from "./termHub";
import { clearCompletedPlan, isEndedRow, problemDetail, resumeToken, rowActions } from "./hubActions";

const term = (o: Partial<TermRow> = {}): TermRow => ({
  id: "t1",
  harness: "claude",
  cwd: "/w/alpha",
  started_unix: 100,
  resume_sid: null,
  pane_pid: 1,
  cols: 80,
  rows: 24,
  bracket_paste_flag: false,
  pane_dead: false,
  exit_code: null,
  grid_owner: null,
  conf_version: 1,
  anchor_pid: null,
  stale: false,
  session_id: null,
  ...o,
});
const row = (o: Partial<TermRow> = {}): HubRow =>
  joinHub([term(o)], [], { labels: {}, pins: new Set() })[0];

describe("clearCompletedPlan", () => {
  const rows = (ts: TermRow[]): HubRow[] => joinHub(ts, [], { labels: {}, pins: new Set() });

  it("removes every ended row, a stale one reap-only, and never a live one (BPH-A4)", () => {
    const plan = clearCompletedPlan(
      rows([
        term({ id: "live1" }),
        term({ id: "dead1", pane_dead: true }),
        term({ id: "gone1", stale: true }),
        term({ id: "dead2", pane_dead: true, exit_code: 1 }),
        term({ id: "both", pane_dead: true, stale: true }),
      ]),
    );
    expect(plan.targets).toEqual([
      { id: "dead1", stale: false },
      { id: "gone1", stale: true },
      { id: "dead2", stale: false },
      { id: "both", stale: false },
    ]);
    expect(plan.title).toBe("Remove 4 ended terminals");
  });

  it("offers stale rows too, and nothing when every row runs", () => {
    const all = rows([term({ id: "live1" }), term({ id: "gone1", stale: true }), term({ id: "gone2", stale: true })]);
    expect(clearCompletedPlan(all).targets.map((t) => t.id)).toEqual(["gone1", "gone2"]);
    expect(clearCompletedPlan(rows([term({ id: "live1" })])).targets).toEqual([]);
  });

  it("the confirm says what goes and that running terminals are not touched", () => {
    const base = "This clears the ended entries and their exit statuses from the list. Running terminals are not touched.";
    const dead = term({ id: "dead1", pane_dead: true });
    expect(clearCompletedPlan(rows([dead]))).toMatchObject({ title: "Remove 1 ended terminal", body: base });
  });
});

describe("rowActions", () => {
  it("a live row can be ended and duplicated, never removed or restarted", () => {
    const a = rowActions(row({ session_id: "s-1" }));
    expect(a.end).toBe(true);
    expect(a.remove).toBe(false);
    expect(a.duplicate).toBe(true);
    expect(a.restart.ok).toBe(false);
  });

  it("an ended (pane_dead) row can be restarted, duplicated and removed, not ended", () => {
    const a = rowActions(row({ pane_dead: true, session_id: "s-1" }));
    expect(a.end).toBe(false);
    expect(a.remove).toBe(true);
    expect(a.duplicate).toBe(true);
    expect(a.restart).toEqual({ ok: true, sid: "s-1" });
  });

  it("a stale row is filed as ended and can be restarted, and its action is Remove (reap-only, BPH-A4)", () => {
    const r = row({ stale: true, resume_sid: "s-2" });
    expect(isEndedRow(r)).toBe(true);
    const a = rowActions(r);
    expect(a.restart).toEqual({ ok: true, sid: "s-2" });
    // It may be alive: Remove is reap-only, so a holder that answers is never ended; Restart asks first.
    expect([a.end, a.remove, a.unanswering]).toEqual([false, true, true]);
  });

  it("changes can be reviewed in every terminal with a folder that something can still read", () => {
    expect(rowActions(row()).review).toBe(true);
    expect(rowActions(row({ harness: "shell" })).review).toBe(true);
    expect(rowActions(row({ pane_dead: true })).review).toBe(true);
    expect(rowActions(row({ cwd: "" })).review).toBe(false);
    expect(rowActions(row({ cwd: null })).review).toBe(false);
  });

  it("only a row that is stale and not reported dead is unanswering", () => {
    expect(rowActions(row()).unanswering).toBe(false);
    expect(rowActions(row({ pane_dead: true })).unanswering).toBe(false);
    const both = rowActions(row({ pane_dead: true, stale: true }));
    expect([both.end, both.remove, both.unanswering]).toEqual([false, true, false]);
  });

  it("session_id wins over resume_sid", () => {
    const r = row({ pane_dead: true, session_id: "bound", resume_sid: "launched" });
    expect(resumeToken(r)).toBe("bound");
    expect(rowActions(r).restart).toEqual({ ok: true, sid: "bound" });
  });

  it("restart is disabled, with a reason, without a token", () => {
    const a = rowActions(row({ pane_dead: true }));
    expect(a.restart).toEqual({ ok: false, why: expect.stringMatching(/session/), door: "/terminals?launch=1&past=1" });
  });

  it.each(["claude", "omp"])("while its session runs outside kb, Restart asks in the launcher and starts nothing (%s)", (harness) => {
    const live = { session_id: "s-1", harness, source: "hook", state: "working", blocked: false, place: "outside" } as LiveStatusRow;
    const ended = term({ harness, pane_dead: true, resume_sid: "s-1" });
    const plan = (l: LiveStatusRow) => rowActions(joinHub([ended], [l], { labels: {}, pins: new Set() })[0]).restart;
    expect(plan(live)).toEqual({ ok: false, why: "its session runs outside kb now", door: null });
    // Silent for a night, or known from its saved copy alone: it runs all the same.
    expect(plan({ ...live, state: "presumed_ended", source: "capture" })).toMatchObject({ ok: false, door: null });
    expect(plan({ ...live, place: undefined })).toEqual({ ok: true, sid: "s-1" });
  });

  it("a session the daemon says is open elsewhere is not one press from a second copy", () => {
    const resume = { available: false, unavailable: "already_open", resume_sid: "s-1", harness: "claude", cwd: "/w/alpha", renderer: null };
    const r = row({ stale: true, ended: { reason: "paused_memory", resume } as unknown as TermRow["ended"], resume_sid: "s-1" });
    expect(rowActions(r).restart).toMatchObject({ ok: false, door: null });
  });

  it("a row that lacks a tool, a folder or the session leads to the launcher; a shell's has no session to choose", () => {
    const door = (p: Parameters<typeof row>[0]) => {
      const { restart } = rowActions(row({ pane_dead: true, ...p }));
      return restart.ok ? "restarts" : restart.door;
    };
    expect(door({ session_id: "s-1" })).toBe("restarts");
    expect(door({ session_id: "s-1", harness: "kimi" })).toBe("/terminals?launch=1&resume=s-1");
    expect(door({ session_id: "s-1", cwd: "" })).toBe("/terminals?launch=1&resume=s-1");
    expect(door({ harness: "" })).toBe("/terminals?launch=1&past=1");
    expect(door({ harness: "shell" })).toBeNull();
  });

  it.each(["a/b", "a b", "-x", "", "x".repeat(129)])("restart refuses the non-plain token %j", (sid) => {
    const a = rowActions(row({ pane_dead: true, resume_sid: sid }));
    expect(a.restart.ok).toBe(false);
  });

  it("restart and duplicate refuse a harness that cannot be launched here", () => {
    const a = rowActions(row({ pane_dead: true, session_id: "s-1", harness: "kimi" }));
    expect(a.restart.ok).toBe(false);
    expect(a.duplicate).toBe(false);
  });

  it("restart and duplicate refuse a relative cwd", () => {
    const a = rowActions(row({ pane_dead: true, session_id: "s-1", cwd: "rel/dir" }));
    expect(a.restart.ok).toBe(false);
    expect(a.duplicate).toBe(false);
  });

  it("attach text is exactly `kb-term attach <id>`", () => {
    expect(rowActions(row({ id: "ab-12" })).attachText).toBe("kb-term attach ab-12");
  });

  it.each(["a;rm -rf x", "A1", "a b", "a".repeat(33), ""])("attach text refuses the non-plain id %j", (id) => {
    expect(rowActions(row({ id })).attachText).toBeNull();
  });
});

describe("problemDetail", () => {
  it("strips the title the api layer prefixes", () => {
    expect(problemDetail("Too Many Requests: terminal limit reached: 2 of 2 live terminals; end one first")).toBe(
      "terminal limit reached: 2 of 2 live terminals; end one first",
    );
    expect(problemDetail("502 Bad Gateway")).toBe("502 Bad Gateway");
  });
});
