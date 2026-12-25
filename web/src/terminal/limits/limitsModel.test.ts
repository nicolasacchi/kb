import { describe, expect, it } from "vitest";
import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import type { UsagePlan } from "../../api/generated/UsagePlan";
import type { UsageWindow } from "../../api/generated/UsageWindow";
import { planProvider } from "../harnessCaps";
import { statusChips, withRendererChip } from "../statusChips";
import { asOfWords, leadingWindow, levelOf, limitChip, planName, planOf, resetWords, usedWords, withLimitChip } from "./limitsModel";

/** Noon in the reader's own time zone, whatever it is. */
const NOW = Math.floor(new Date(2027, 0, 5, 12, 0, 0).getTime() / 1000);
const win = (o: Partial<UsageWindow> = {}): UsageWindow => ({
  window: "5h",
  label: "Claude 5 Hour",
  shared: true,
  used_pct: 40,
  resets_at: NOW + 3600,
  fetched_at: NOW - 60,
  source: "omp",
  status: "ok",
  ...o,
});
const plan = (windows: UsageWindow[], o: Partial<UsagePlan> = {}): UsagePlan => ({ provider: "anthropic", account: null, windows, ...o });
const reply = (plans: UsagePlan[]): UsageLimitsReply => ({ checked_at: NOW, reason: null, plans });

describe("the words of a window", () => {
  it.each([
    [{ used_pct: 79 }, "ok", "79% used"],
    [{ used_pct: 80 }, "nearly", "80% used, nearly full"],
    // The provider still lets requests through: full is not used up.
    [{ used_pct: 100 }, "nearly", "100% used, nearly full"],
    [{ used_pct: 97, status: "exhausted" as const }, "used-up", "used up"],
    [{ used_pct: null }, "ok", "not used up"],
  ])("%o is %s", (o, level, words) => {
    expect(levelOf(win(o))).toBe(level);
    expect(usedWords(win(o))).toBe(words);
  });

  it.each([
    [30, "resets in less than a minute"],
    [59 * 60, "resets in 59 min"],
    [2 * 3600 + 10 * 60, "resets in 2 h 10 min"],
    [3 * 3600, "resets in 3 h"],
  ])("a reset %i s away", (left, words) => {
    expect(resetWords(win({ resets_at: NOW + left }), NOW)).toBe(words);
  });

  it("a reset days away names the day, and an unknown one nothing", () => {
    expect(resetWords(win({ resets_at: NOW + 3 * 86_400 }), NOW)).toMatch(/^resets on Fri,? 8 Jan$/);
    expect(resetWords(win({ resets_at: null }), NOW)).toBeNull();
  });

  it("the time of a figure has its day when that was not today", () => {
    expect(asOfWords(win({ fetched_at: NOW - 78 * 60 }), NOW)).toBe("as of 10:42");
    expect(asOfWords(win({ fetched_at: NOW - 86_400 }), NOW)).toMatch(/^as of Mon,? 4 Jan, 12:00$/);
  });
});

describe("leadingWindow", () => {
  it("is the used-up one, else the fullest, and of two alike the one that resets last", () => {
    const low = win({ used_pct: 10 });
    const high = win({ window: "7d", used_pct: 60 });
    expect(leadingWindow(plan([low, high]), NOW)).toBe(high);
    const gone = win({ status: "exhausted", used_pct: 97 });
    const goneLonger = win({ window: "7d", status: "exhausted", resets_at: NOW + 7200 });
    expect(leadingWindow(plan([gone, high, goneLonger]), NOW)).toBe(goneLonger);
  });

  it("one model's allowance does not stand for the plan, nor a window that has reset", () => {
    const one = win({ window: "7d:opus", shared: false, status: "exhausted" });
    const whole = win({ window: "7d", used_pct: 20 });
    expect(leadingWindow(plan([one, whole]), NOW)).toBe(whole);
    expect(leadingWindow(plan([one]), NOW)).toBe(one);
    expect(leadingWindow(plan([one]), NOW, true)).toBeNull();
    expect(leadingWindow(plan([win({ resets_at: NOW })]), NOW)).toBeNull();
  });
});

describe("the plan of a session", () => {
  it("is known for Claude and Codex, for omp by the provider its status names, and for nobody else", () => {
    expect(planProvider("claude", undefined)).toBe("anthropic");
    expect(planProvider("codex", undefined)).toBe("openai-codex");
    expect(planProvider("omp", undefined)).toBeNull();
    expect(planProvider("omp", "xai-oauth")).toBe("xai-oauth");
    expect(planProvider("grok", undefined)).toBeNull();
    expect(planProvider("constructor", undefined)).toBeNull();
  });

  it("among several accounts of a provider is only the one the harness itself reported", () => {
    const a = plan([win()], { account: "ab*" });
    const b = plan([win()], { account: "cd*" });
    const own = plan([win({ source: "claude-code" })], { account: "Claude Code" });
    expect(planOf(reply([a]), "claude", "anthropic")).toBe(a);
    expect(planOf(reply([a, b]), "claude", "anthropic")).toBeNull();
    expect(planOf(reply([a, b, own]), "claude", "anthropic")).toBe(own);
    expect(planOf(reply([a, b, own]), "omp", "anthropic")).toBeNull();
    expect(planName(a)).toBe("Claude (ab*)");
    expect(planName(plan([], { provider: "a-new-one" }))).toBe("a-new-one");
  });
});

describe("limitChip", () => {
  it("says nothing below 80%, a figure from there, and a sentence with the time when it is used up", () => {
    expect(limitChip(plan([win({ used_pct: 79 })]), NOW)).toBeNull();
    expect(limitChip(plan([win({ used_pct: 84 })]), NOW)).toMatchObject({ id: "limit", level: "nearly", label: "Claude limit 84%" });
    const gone = limitChip(plan([win({ status: "exhausted", resets_at: NOW + 9000 })]), NOW);
    expect(gone).toMatchObject({ level: "used-up", label: "Claude limit used up, resets at 14:30" });
    expect(gone?.title).toBe("Claude 5 Hour: used up, resets at 14:30, as of 11:59");
    const later = limitChip(plan([win({ status: "exhausted", resets_at: NOW + 86_400 })]), NOW);
    expect(later?.label).toMatch(/^Claude limit used up, resets on Wed,? 6 Jan at 12:00$/);
  });

  it("stands first in the row, behind only the session that is not saved", () => {
    const limit = limitChip(plan([win({ used_pct: 90 })]), NOW);
    const ids = (chips: ReturnType<typeof statusChips>): string[] => withLimitChip(chips, limit).map((c) => c.id);
    expect(ids(withRendererChip(statusChips({ model: "m" }), "fullscreen", "claude"))).toEqual(["limit", "renderer", "model"]);
    expect(ids(statusChips({ model: "m", save: { state: "behind", copy: true } }))).toEqual(["save", "limit", "model"]);
    const chips = statusChips({ model: "m" });
    expect(withLimitChip(chips, null)).toBe(chips);
  });
});
