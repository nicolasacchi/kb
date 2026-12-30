// PERMCARD - what the card says: one sentence, the exact text, and what kb does not know, from a request on the
// board and from a live row, for both programs.
import { describe, expect, it } from "vitest";
import type { DispatchAct } from "../api/dispatch";
import type { LiveStatusRow } from "../api/sessions";
import { FIRST_LINE, NOT_THE_CONTENT, NOT_THE_PLAN, NO_FOLDER, NO_TEXT, SHORT_VALUES, doingWords, factsOfRequest, factsOfRow } from "./permissionWords";

const request = (tool: string, args: string, over: Partial<DispatchAct> = {}): DispatchAct =>
  ({
    to: { session_id: "s", harness: "claude", cwd_basename: "demo" },
    answers: { tool, args_sha: "a", args_scrubbed: args },
    ...over,
  }) as DispatchAct;
const row = (over: Partial<LiveStatusRow> = {}): LiveStatusRow =>
  ({ session_id: "s", blocked: true, cwd: "/w/demo", request: { kind: "permission", tool: "Bash", summary: "cargo test" }, ...over }) as LiveStatusRow;

describe("what the agent wants to do", () => {
  it.each([
    ["Bash", "run a command"],
    ["bash", "run a command"],
    ["Write", "write a file"],
    ["Edit", "change a file"],
    ["WebFetch", "open an address"],
    ["mcp__tracker__get_issue", 'use the tool "get_issue" of the MCP server "tracker"'],
    ["constructor", 'use the tool "constructor"'],
    [undefined, "do something that needs your permission"],
  ])("%s", (tool, words) => {
    expect(doingWords(tool)).toBe(words);
  });
});

describe("a request on the board", () => {
  it("has the whole command in place of its start, and the folder in full", () => {
    const long = `${"x".repeat(3000)} && rm -rf build`;
    const f = factsOfRequest(request("Bash", `${"x".repeat(1990)}...[truncated]`, { shown_text: long, cwd: "/w/demo" }));
    expect(f).toEqual({ says: "Claude wants to run a command, in the project folder demo.", folder: "/w/demo", text: long, acts: ["delete"], notes: [] });
  });

  it("says of a cut that it is one, and how much kb has", () => {
    const note = "This is not all of it: kb got 1,234 characters. The rest is in the terminal.";
    expect(factsOfRequest(request("Bash", "x", { shown_text: "x".repeat(1234), shown_cut: true })).notes).toEqual([note]);
    // A caller who gets only the ledger's text.
    expect(factsOfRequest(request("Bash", `${"x".repeat(1220)}...[truncated]`)).notes).toEqual([note]);
  });

  it("says what an older daemon, another tool or a file tool leaves out", () => {
    expect(factsOfRequest(request("WebFetch", "url=https://a")).notes).toEqual([SHORT_VALUES]);
    expect(factsOfRequest(request("WebFetch", "url=https://a", { shown_text: "url=https://a" })).notes).toEqual([]);
    expect(factsOfRequest(request("Write", "/w/demo/a")).notes).toEqual([NOT_THE_CONTENT]);
    expect(factsOfRequest(request("Bash", "(no arguments)", { to: { harness: "claude", cwd_basename: "" } })).notes).toEqual([NO_TEXT, NO_FOLDER]);
  });

  it("names the helper that asks, and omp's plan as a plan", () => {
    const omp = { harness: "omp", cwd_basename: "demo" };
    expect(factsOfRequest(request("bash", "ls", { to: omp, asked_by: "judge" })).says).toBe('The helper "judge" of omp wants to run a command, in the project folder demo.');
    const plan = factsOfRequest(request("plan_review", "rm the loader", { to: omp }));
    expect(plan).toMatchObject({ says: "omp wants to start on its plan, in the project folder demo.", text: "rm the loader", acts: [], notes: [NOT_THE_PLAN] });
  });
});

describe("the question a live row reports", () => {
  it("is its first line until the screen was read, then the prompt as it stands there", () => {
    expect(factsOfRow(row(), "claude")).toEqual({
      says: "Claude wants to run a command, in the project folder demo.",
      folder: "/w/demo",
      text: "cargo test",
      acts: [],
      notes: [FIRST_LINE],
    });
    const prompt = ["Bash command", "  cargo test", "  && git push --force", "Do you want to proceed?", "\u276f 1. Yes", "  2. No"];
    expect(factsOfRow(row(), "claude", prompt)).toMatchObject({ text: prompt.join("\n"), acts: ["force-push"], notes: [] });
  });

  it("omp reports a reason, not the command: the card says so and does not show it as one", () => {
    const asks = row({ request: { kind: "permission", tool: "bash", summary: "approval required" } });
    const f = factsOfRow(asks, "omp");
    expect(f.text).toBeUndefined();
    expect(f.notes).toEqual([NO_TEXT, "omp says: approval required"]);
    expect(factsOfRow(asks, "omp", [" Bash: rm -rf x", " \u276f Approve", "   Deny"])).toMatchObject({ acts: ["delete"], notes: [] });
  });

  it("omp's newer extension reports what it wants to run, as Claude's hook does; the reason beside it tells them apart", () => {
    const asks = (summary: string) => row({ request: { kind: "permission", tool: "bash", summary }, detail_reason: "bash: approval required" });
    expect(factsOfRow(asks("git push -f"), "omp")).toMatchObject({ text: "git push -f", acts: ["force-push"], notes: [FIRST_LINE] });
    expect(factsOfRow(asks("approval required"), "omp").notes).toEqual([NO_TEXT, "omp says: approval required"]);
    // Each was cut at its own length.
    const long = "needs approval ".repeat(12);
    const cut = row({ request: { kind: "permission", tool: "bash", summary: long.slice(0, 120) }, detail_reason: `bash: ${long}`.slice(0, 120) });
    expect(factsOfRow(cut, "omp").text).toBeUndefined();
  });

  it("an older hook names only the tool; off this machine only the folder's name is known", () => {
    const f = factsOfRow(row({ request: undefined, blocked_tool: "Bash", cwd: undefined }), "claude");
    expect(f).toEqual({ says: "Claude wants to run a command.", acts: [], notes: [NO_TEXT, NO_FOLDER] });
    expect(factsOfRow(row({ request: undefined, blocked_tool: "Bash", detail_reason: "Permission wanted" }), "claude").notes).toEqual([NO_TEXT, "Claude says: Permission wanted"]);
    expect(factsOfRow(row({ cwd: "demo" }), "claude").folder).toBeUndefined();
  });

  it("a character that hides or turns text shows as a mark", () => {
    expect(factsOfRow(row({ request: { kind: "permission", tool: "Bash", summary: "ls \u202ex" } }), "claude").text).toBe("ls \ufffdx");
  });
});
