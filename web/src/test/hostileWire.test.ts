// @vitest-environment jsdom
//
// BPH A2 — the hostile-wire harness. Every golden in tests/fixtures/terms-list-v1.json is
// bent into variants (each field nulled, removed, wrong-typed; all nulled; id only) and run
// through the decoder and then through EVERY pure consumer an app-wide host (the notifier,
// the nav, the switcher) calls. The bar is "does not throw" and "no NaN in a label": it is
// the test the 2026-12-22 blank page needed (one stale row's null cwd reached cwd.split in
// NotifyHost, outside any boundary).
import { describe, expect, it, vi } from "vitest";
import { decodeTermRow, type TermRow } from "../api/terms";
import { relativeAge } from "../lib/time";
import { cwdBase } from "../components/TermControls";
import { cwdSuggestions } from "../lib/termLaunch";
import { cwdBasename, cwdProject, resolveBinding } from "../terminal/binding";
import { trustedOwner } from "../terminal/gridOwner";
import { isEndedRow, resumeToken, rowActions } from "../terminal/hub/hubActions";
import { noteProjects, outsideRows, scopeRows } from "../terminal/hub/scope";
import { filterHub, hubFilterOptions, joinHub, needsYouIds, orderHub, termHarness, type HubPrefs } from "../terminal/hub/termHub";
import { buildSwitcher } from "../terminal/switcher/switcherModel";
import { isUnplaced } from "../terminal/hub/activity";
import { groupHub, groupSummary } from "../terminal/hub/hubGroups";
import { columnOrder } from "../terminal/hub/columnOrder";
import { groupSheet, stepTerm } from "../terminal/hub/switchModel";
import { endAllTargets } from "../terminal/hub/EndAllLive";
import { miniModel } from "../terminal/rail/mini/miniModel";
import { buildNow } from "../terminal/rail/now/nowModel";
import { holdStale, newTermsMemory, presentTerms, releaseHeld } from "../terminal/useTerms";
import { parseHubUrl } from "../terminal/hub/termHub";
import { loadPrefs } from "../terminal/hub/termPrefs";
import { NONE_VIEWED, fold, transitions, type AttnEvent, type AttnRow } from "../terminal/notify/derive";
import { __resetMarks, setMarks, type TermMarks } from "../terminal/notify/attention";
import { attentionTotal, finishedUnseenCount } from "../terminal/notify/attentionCount";
import { eventLabel, eventTag, eventText, eventUrl } from "../terminal/notify/notifyText";
import type { LiveStatusRow } from "../api/sessions";
import { hostileVariants, loadTermsGoldens } from "./hostileWire";

vi.mock("../hooks/useArtifactHost", () => ({
  useIdentity: () => ({ terminal_admitted: true }) as never,
}));
import { blockedTermCount } from "../hooks/useNavState";

const PREFS: HubPrefs = { labels: {}, pins: new Set<string>() };
const NOW_MS = Date.UTC(2026, 11, 22);

/** The notify chain NotifyHost runs on a terminals + live-status snapshot (derive, marks, wording). */
function consumeNotify(rows: TermRow[], texts: string[]): void {
  const live = rows
    .filter((r) => typeof r.session_id === "string")
    .map((r) => ({ session_id: r.session_id, state: "working", blocked: false, title: "live" }) as unknown as LiveStatusRow);
  const attn = (blocked: boolean, state: AttnRow["state"], ended: boolean | null): AttnRow[] =>
    joinHub(rows, live, loadPrefs()).map((h) => ({
      termId: h.term.id,
      sid: h.term.session_id ?? null,
      state: h.live?.state ?? h.term.state ?? state,
      blocked: blocked || h.term.blocked === true || h.live?.blocked === true,
      agents: false,
      ended: ended ?? h.term.pane_dead,
      title: h.title,
      project: h.project,
    }));
  const before = attn(false, "working", false);
  const afters = [attn(true, "waiting", false), attn(false, "waiting", true), attn(false, "finished", null), before];
  const marks: Record<string, { asks: boolean; finishedUnseen: boolean }> = {};
  for (const after of afters) {
    // Nothing on screen, and the first terminal on screen (a page shows one or two).
    for (const viewed of [NONE_VIEWED, new Set(rows[0] ? [rows[0].id] : [])]) {
      const events: AttnEvent[] = [
        ...fold(transitions(null, after, viewed)),
        ...fold(transitions(before, after, viewed)),
        ...transitions(before, after, viewed),
        // A summary event (more than MAX_INDIVIDUAL) and the plain kinds, for the wording.
        { kind: "summary", count: 5, asks: 2, finished: 3 },
        { kind: "summary", count: 2, asks: 0, finished: 2 },
        { kind: "summary", count: 2, asks: 2, finished: 0 },
      ];
      for (const e of events) texts.push(eventText(e), eventLabel(e), eventUrl(e), eventTag(e));
    }
    for (const r of after) {
      const asks = r.blocked && r.sid !== null && !r.ended;
      if (asks || r.state === "finished") marks[r.termId] = { asks, finishedUnseen: r.state === "finished" };
    }
  }
  setMarks(marks as TermMarks);
  finishedUnseenCount(marks as TermMarks);
  attentionTotal(rows.length, marks as TermMarks);
  attentionTotal(Number.NaN, marks as TermMarks);
  __resetMarks();
  for (const r of rows) {
    parseHubUrl(`/term/${r.id}`, "");
    texts.push(eventUrl({ kind: "asks", termId: r.id, title: "", project: "" }));
  }
}

function consume(rows: TermRow[]): string[] {
  const texts: string[] = [];
  consumeNotify(rows, texts);
  const hub = joinHub(rows, [], PREFS);
  const ordered = orderHub(hub).rows;
  filterHub(hub, { harness: null, needs: true });
  filterHub(hub, { harness: "omp", needs: false });
  noteProjects(hub);
  for (const scope of [{ project: "unknown" }, { group: "g_0123456789ab" }]) outsideRows(hub, scopeRows(hub, scope));
  hubFilterOptions(hub);
  needsYouIds(ordered);
  for (const h of hub) {
    isEndedRow(h);
    rowActions(h);
    resumeToken(h);
    texts.push(h.title, h.project, termHarness(h.term), relativeAge(h.needsSince ?? h.term.started_unix, NOW_MS));
  }
  // TERMUI consumers: the project groups, the switcher's walk, the end-all list, the rail models.
  for (const g of groupHub(hub)) {
    texts.push(g.project, groupSummary(g.counts));
  }
  groupSheet(hub, hub[0]?.project ?? null);
  columnOrder(hub);
  stepTerm(hub, hub[0]?.term.id ?? null, 1, "live");
  stepTerm(hub, null, -1, "needs");
  endAllTargets(hub);
  for (const h of hub) {
    const m = miniModel(h);
    texts.push(m?.state.word ?? "");
    texts.push(h.activity.headline);
  }
  for (const r of rows) {
    buildNow({ termId: r.id, terms: rows, nowUnix: NOW_MS / 1000 });
    buildNow({ termId: r.id, sid: "s-x", terms: rows, nowUnix: NOW_MS / 1000 });
    isUnplaced(r);
  }
  // The list read's own layers (hold a stale row for one read, carry the last known facts), twice over.
  const mem = newTermsMemory();
  presentTerms(mem, rows, null);
  presentTerms(mem, rows.map((r) => ({ ...r, stale: true })), null);
  holdStale(null, rows);
  releaseHeld(mem);
  for (const r of rows) {
    texts.push(cwdBase(r.cwd), cwdProject(r.cwd) ?? "", cwdBasename(r.cwd) ?? "");
    resolveBinding(r);
    trustedOwner(r, { cols: 80, rows: 24 });
    trustedOwner(r, null);
  }
  blockedTermCount(rows);
  blockedTermCount(rows, new Map([["x", 1]]));
  buildSwitcher(rows, [], PREFS, {}, rows[0]?.id ?? null);
  cwdSuggestions([], rows.map((r) => r.cwd));
  return texts;
}

describe("hostile terminal wire", () => {
  const goldens = loadTermsGoldens();

  it("the goldens cover the four row kinds", () => {
    expect(goldens.map((g) => g.name)).toEqual(["live", "stale", "pane_dead", "unknown_harness"]);
  });

  for (const golden of goldens) {
    it(`${golden.name}: every variant decodes and no consumer throws`, () => {
      const variants = hostileVariants(golden);
      expect(variants.length).toBeGreaterThan(20);
      const all: TermRow[] = [];
      for (const v of variants) {
        const row = decodeTermRow(v.row);
        expect(row, v.label).not.toBeNull();
        all.push(row!);
        const texts = consume([row!]);
        for (const t of texts) expect(t, v.label).not.toMatch(/NaN|undefined|null/);
      }
      // Every variant at once (a list with many hostile rows), then the order reversed.
      expect(() => consume(all)).not.toThrow();
      expect(() => consume([...all].reverse())).not.toThrow();
    });
  }

  it("a stale row decodes to a row, not a drop, and reads as unknown, never as 56 years", () => {
    const stale = goldens.find((g) => g.name === "stale")!;
    const row = decodeTermRow(stale.row)!;
    expect(row.stale).toBe(true);
    const [h] = joinHub([row], [], PREFS);
    // #683's title ladder: a row with no harness and no session never answered, so its id is
    // the one thing that tells it apart (resolveTitle's fallback), and it reads as ended.
    expect(h.title).toBe(row.id);
    expect(h.titleSource).toBe("fallback");
    expect(h.run).toBe("ended");
    expect(termHarness(row)).toBe("unknown");
    expect(relativeAge(h.term.started_unix, NOW_MS)).toBe("");
    expect(isEndedRow(h)).toBe(true);
  });

  it("hostile prefs (non-string labels, odd ids) do not throw", () => {
    const rows = goldens.map((g) => decodeTermRow(g.row)!);
    const prefs = { labels: { abcd1234: 5, deadbeef: null }, pins: new Set(["abcd1234", ""]) } as unknown as HubPrefs;
    expect(() => joinHub(rows, [], prefs)).not.toThrow();
  });

  it("a row without a usable id is dropped by the decoder, never passed on", () => {
    for (const bad of [null, undefined, 5, "x", [], {}, { id: "" }, { id: 7 }]) {
      expect(decodeTermRow(bad)).toBeNull();
    }
  });
});
