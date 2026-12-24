// One message to several terminals: what is stopped, and which failures may be tried again.

import { describe, expect, it } from "vitest";
import { DROPPED_TEXT, HUNG_TEXT, INTERRUPTED_TEXT, LOST_BEFORE_TEXT } from "../inputLine";
import { DriveError } from "../phone/driveError";
import { resultOfError, stopReason, totals } from "./manyModel";

describe("stopReason", () => {
  it("a command goes only where it opens no menu in any chosen agent, and the reason names the others", () => {
    expect(stopReason(" /compact keep the plan ", ["claude", "omp"])).toBeNull();
    expect(stopReason("/model", ["claude", "omp"])).toMatch(/\/model may open a menu in Claude Code, omp\./);
    // `/new` is a plain command of omp only.
    expect(stopReason("/new", ["omp"])).toBeNull();
    expect(stopReason("/new", ["omp", "claude", "claude"])).toMatch(/in Claude Code\./);
    expect(stopReason("/compact", ["codex"])).toMatch(/in Codex\./);
    expect(stopReason("/compact\nand go on", ["claude"])).toMatch(/one line/);
  });

  it("a text for the file list is stopped; any other text goes, with a slash or an @ further in too", () => {
    expect(stopReason("@notes.md read this", ["claude"])).toMatch(/list of files/);
    for (const t of ["use the CI", "read @notes.md", "run\n/compact"]) expect(stopReason(t, ["claude", "codex"]), t).toBeNull();
  });
});

describe("resultOfError", () => {
  it("only what wrote nothing for certain is a refusal, which can be tried again", () => {
    const refused = [
      new DriveError(409, "urn:kb:errors:term-blocked", "x"),
      new DriveError(409, "urn:kb:errors:something-new", "x"),
      new DriveError(422, "urn:kb:errors:terminal-refused", "x"),
      new DriveError(404, null, "404 Not Found"),
      new DriveError(429, null, "429"),
      new DriveError(0, null, LOST_BEFORE_TEXT),
      new DriveError(0, null, INTERRUPTED_TEXT),
      new DriveError(0, null, DROPPED_TEXT),
    ];
    for (const e of refused) expect(resultOfError(e).kind, e.detail).toBe("refused");
    const unknown = [
      new DriveError(0, null, HUNG_TEXT),
      new DriveError(503, "urn:kb:errors:terminal-runner-unavailable", "x"),
      new DriveError(504, null, "504 Gateway Timeout"),
      new DriveError(408, null, "408"),
      new TypeError("Failed to fetch"),
      new SyntaxError("Unexpected end of JSON input"),
    ];
    for (const e of unknown) expect(resultOfError(e).kind, e.message).toBe("unknown");
  });
});

describe("totals", () => {
  it("counts each kind, and names only those there are", () => {
    expect(totals([{ kind: "sent" }, { kind: "sent" }])).toBe("Sent to 2.");
    expect(totals([{ kind: "sent" }, { kind: "refused", why: "x" }, { kind: "written" }, { kind: "unknown" }])).toBe(
      "Sent to 1. 1 not sent. 1 written but not sent. 1 not known.",
    );
  });
});
