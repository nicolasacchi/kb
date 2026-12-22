import { describe, expect, it } from "vitest";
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

  it("removes what the runner reported as ended, never a terminal that is only not answering", () => {
    const plan = clearCompletedPlan(
      rows([
        term({ id: "live1" }),
        term({ id: "dead1", pane_dead: true }),
        term({ id: "gone1", stale: true }),
        term({ id: "dead2", pane_dead: true, exit_code: 1 }),
        term({ id: "both", pane_dead: true, stale: true }),
      ]),
    );
    expect(plan.targets).toEqual(["dead1", "dead2", "both"]);
    expect(plan.title).toBe("Remove 3 ended terminals");
  });

  it("offers nothing when every completed row is only not answering", () => {
    const all = rows([term({ id: "live1" }), term({ id: "gone1", stale: true }), term({ id: "gone2", stale: true })]);
    // Both are filed under Completed, and neither may be ended in bulk.
    expect(all.filter(isEndedRow).map((r) => r.term.id)).toEqual(["gone1", "gone2"]);
    expect(clearCompletedPlan(all).targets).toEqual([]);
  });

  it("the confirm says what stays, in the singular and the plural, and nothing when nothing stays", () => {
    const base = "This clears the ended entries and their exit statuses from the list. Running terminals are not touched.";
    const dead = term({ id: "dead1", pane_dead: true });
    expect(clearCompletedPlan(rows([dead]))).toMatchObject({ title: "Remove 1 ended terminal", body: base });
    expect(clearCompletedPlan(rows([dead, term({ id: "g1", stale: true })])).body).toBe(
      `${base} 1 terminal that is not answering stays: remove it with its own Remove.`,
    );
    expect(
      clearCompletedPlan(rows([dead, term({ id: "g1", stale: true }), term({ id: "g2", stale: true })])).body,
    ).toBe(`${base} 2 terminals that are not answering stay: remove each with its own Remove.`);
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

  it("a stale row is filed as ended and can be restarted, but its kill is End, asked with the truth", () => {
    const r = row({ stale: true, resume_sid: "s-2" });
    expect(isEndedRow(r)).toBe(true);
    const a = rowActions(r);
    expect(a.restart).toEqual({ ok: true, sid: "s-2" });
    // It may be alive: never "Remove", and every action that kills it asks first.
    expect([a.end, a.remove, a.unanswering]).toEqual([true, false, true]);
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
    expect(a.restart.ok).toBe(false);
    if (!a.restart.ok) expect(a.restart.why).toMatch(/session/);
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
