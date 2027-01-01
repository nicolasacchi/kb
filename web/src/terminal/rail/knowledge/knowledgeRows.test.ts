import { describe, expect, it } from "vitest";
import type { MemoryAbout } from "../../../api/generated/MemoryAbout";
import type { RecallHit } from "../../../api/generated/RecallHit";
import { ASK_MAX, REF_MAX, agoText, askLine, firstSentence, flattenRef, fromHit, placeText, reaches, reachesOthers, reportText, rowTitle, saidOf, withVerdict, withoutVerdict } from "./knowledgeRows";

describe("flattenRef", () => {
  it("collapses newline, CR and tab runs to one space and trims", () => {
    const out = flattenRef({ title: "  a\n\nb\r\nc\td ", kb: "mem", source_relative: "x/y.html" });
    expect(out).toBe("[a b c d] (mem/x/y.html)");
    expect(out).not.toMatch(/[\n\r\t]/);
  });
  it("caps at 400 chars and never ends with a newline", () => {
    const out = flattenRef({ title: "t".repeat(900), kb: "mem", source_relative: "x.html" });
    expect(out.length).toBeLessThanOrEqual(REF_MAX);
    expect(out.endsWith("\n")).toBe(false);
  });
  it("keeps the (kb/path) locator when a long title is cut", () => {
    const out = flattenRef({ title: "t".repeat(900), kb: "mem", source_relative: "x/y.html" });
    expect(out.length).toBeLessThanOrEqual(REF_MAX);
    expect(out.endsWith("] (mem/x/y.html)")).toBe(true);
  });
  it("strips C0 and DEL bytes", () => {
    const out = flattenRef({ title: "a\u001b[31mb\u0007\u007fc", kb: "m" });
    expect(out).toBe("[a[31mbc] (m)");
    expect(out).not.toMatch(/[\u0000-\u001f\u007f]/);
  });
  it("names the kb alone when there is no source path", () => {
    expect(flattenRef({ title: "t", kb: "mem" })).toBe("[t] (mem)");
  });
  it("uses the unresolved placeholder for a missing title", () => {
    expect(rowTitle({ title: undefined })).toBe("(memory no longer resolves)");
  });
});

describe("askLine", () => {
  const m = { kb: "memory", id: "m1", title: "The tests use port 5433" };
  it("is one line with his words and the command", () => {
    expect(askLine(m, " the port\nis 5434 ")).toBe(
      'The kb memory m1 "The tests use port 5433" is wrong or old. What is right: the port is 5434. Check it, then run: kb remember "<text>" --summary "<sentence>" --supersedes m1 --kb memory',
    );
    expect(askLine(m, "")).not.toContain("What is right");
    expect(askLine(m, "It is 5434!")).toContain("It is 5434! Check");
  });
  it("a title with newlines, quotes and control bytes stays inside its quotes", () => {
    const line = askLine({ ...m, title: 'a\n"b"\r\u001b[2Jc' }, "x");
    // eslint-disable-next-line no-control-regex
    expect(line).not.toMatch(/[\u0000-\u001f]/);
    expect(line).toContain("\"a 'b'[2Jc\"");
  });
  it("cuts the title and never his words or the command", () => {
    const right = "w".repeat(280);
    const line = askLine({ ...m, title: "t".repeat(400) }, right);
    expect(line.length).toBeLessThanOrEqual(ASK_MAX);
    expect(line).toContain(`${right}. Check it`);
    expect(line.endsWith("--supersedes m1 --kb memory")).toBe(true);
    expect(line).toContain(`"${"t".repeat(59)}\u2026"`);
  });
});

describe("words of a row", () => {
  const about = (over: Partial<MemoryAbout> = {}): MemoryAbout => ({ sentence: "s", reach: { every_project: false, projects: ["webshop"] }, ...over });
  const at = (a: MemoryAbout) => placeText({ kb: "memory", id: "m", about: a });
  it("who gets it", () => {
    expect(at(about())).toBe("webshop");
    expect(at(about({ reach: { every_project: false, projects: ["memory-site", "webshop"] } }))).toBe("site, webshop");
    expect(at(about({ reach: { every_project: true, projects: [] } }))).toBe("all projects");
    expect(at(about({ reach: { every_project: true, projects: [] }, only_when_named: true }))).toBe("shared");
    expect(at(about({ reach: { every_project: false, projects: [] } }))).toBe("no project");
  });
  it("who gets a hit of the search", () => {
    const kbs = [{ name: "memory", memory_scope: "global" }, { name: "memory-webshop", memory_scope: "project" }] as never;
    const hit = (over: Partial<RecallHit>) => placeText(fromHit({ id: "m", kb: "memory", title: "t", pinned: false, global: false, linked_kbs: [], ...over } as RecallHit, kbs, 0));
    expect(hit({})).toBe("shared");
    expect(hit({ pinned: true })).toBe("all projects");
    expect(hit({ global: true })).toBe("all projects");
    expect(hit({ linked_kbs: ["site"] })).toBe("site");
    expect(hit({ kb: "memory-webshop", pinned: true })).toBe("webshop");
  });
  it("a project goes by more than one name", () => {
    expect(reaches(about({ reach: { every_project: false, projects: ["shop"] } }), ["webshop", "shop"])).toBe(true);
    expect(reaches(about({ reach: { every_project: false, projects: ["site"] } }), ["webshop"])).toBe(false);
    expect(reachesOthers(about(), ["webshop"])).toBe(false);
    expect(reachesOthers(about({ reach: { every_project: false, projects: ["site", "webshop"] } }), ["webshop"])).toBe(true);
    expect(reachesOthers(about({ reach: { every_project: true, projects: [] } }), ["webshop"])).toBe(true);
  });
  it("how long ago", () => {
    const now = 1_800_000_000;
    const ago = (s: number) => agoText(now - s, now * 1000);
    expect([ago(5), ago(240), ago(3600), ago(7200), ago(86_400), ago(5 * 86_400), ago(21 * 86_400), ago(70 * 86_400), ago(800 * 86_400)]).toEqual(["now", "4 min ago", "1 hour ago", "2 hours ago", "yesterday", "5 days ago", "3 weeks ago", "2 months ago", "2 years ago"]);
    expect(agoText(undefined, now)).toBe("");
  });
  it("a report says who, when and why", () => {
    const at = Date.UTC(2026, 11, 26, 12) / 1000;
    expect(reportText({ comment_id: "c", reason: "the date is 12 January", by: "claude", at })).toBe("Claude Code reported it as wrong on 26 Dec: the date is 12 January");
    expect(reportText({ comment_id: "c", reason: "", by: "unknown", at: 0 })).toBe("An agent reported it as wrong.");
  });
  it("the first sentence", () => {
    expect(firstSentence("\n  The port is 5.433 today. Not 5432.\nmore", 200)).toBe("The port is 5.433 today.");
    expect(firstSentence("no end\nmore", 200)).toBe("no end");
    expect(firstSentence("x".repeat(300), 200)).toHaveLength(200);
  });
});

describe("verdicts", () => {
  it("the three stand beside each other, and one for another project says nothing here", () => {
    const all = withVerdict(withVerdict(withVerdict([], "useful"), "not_here", { project: "site" }), "wrong", { note: "n" });
    expect(saidOf(all, "webshop")).toMatchObject({ useful: true, here: undefined, wrong: { note: "n" } });
    expect(saidOf(all, "memory-site").here).toBeDefined();
    const back = withoutVerdict(withVerdict(all, "not_here", { project: "webshop" }), "not_here", "webshop");
    expect(back.map((v) => v.verdict)).toEqual(["useful", "not_here", "wrong"]);
    expect(saidOf(withoutVerdict(all, "wrong"), "webshop")).toMatchObject({ useful: true, wrong: undefined });
  });
});
