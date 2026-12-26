import { describe, expect, it } from "vitest";
import { unsavedLoss, unsavedNote } from "./unsaved";

const NOW_SECS = 1_800_000_000;
const NOW = NOW_SECS * 1000;

describe("unsavedNote", () => {
  it("says nothing while the session is saved or nothing is known", () => {
    expect(unsavedNote(undefined, NOW)).toBeNull();
    expect(unsavedNote(null, NOW)).toBeNull();
    expect(unsavedNote({ state: "saved", copy: false }, NOW)).toBeNull();
  });

  it("says since when, and whether kb has a copy", () => {
    const kept = unsavedNote({ state: "behind", since: NOW_SECS, copy: true }, NOW)!;
    expect(kept.label).toMatch(/^Not saved since .+/);
    expect(kept.text).toContain("no longer saves this session to its own file since ");
    expect(kept.text).toContain("kb keeps a copy.");
    const lost = unsavedNote({ state: "behind", since: NOW_SECS, copy: false }, NOW)!;
    expect(lost.text).toContain("kb has no copy");
    expect(lost.text).not.toContain("keeps");
  });

  it("names the day when it was not today", () => {
    const today = unsavedNote({ state: "behind", since: NOW_SECS, copy: true }, NOW)!;
    const older = unsavedNote({ state: "behind", since: NOW_SECS - 3 * 86_400, copy: true }, NOW)!;
    expect(older.label.length).toBeGreaterThan(today.label.length);
  });

  it("says it as well when only kb noticed", () => {
    const found = unsavedNote({ state: "missing", since: NOW_SECS, copy: false }, NOW)!;
    expect(found.label).toMatch(/^Not saved since .+/);
    expect(found.text).toContain("kb gets nothing of this session any more");
  });

  it("says what stopping the agent costs, and nothing while it is saved", () => {
    expect(unsavedLoss({ state: "saved", copy: false }, NOW)).toBeNull();
    const lost = unsavedLoss({ state: "missing", since: NOW_SECS, copy: false }, NOW)!;
    expect(lost).toContain("does not come back with Resume");
  });

  it("leaves the time out when it is not known", () => {
    expect(unsavedNote({ state: "behind", copy: true }, NOW)!.label).toBe("Not saved");
  });
});
