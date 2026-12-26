import { describe, expect, it } from "vitest";
import { decodeGoOn } from "../../api/goOnDecode";
import { stopNote } from "./goOn";

const NOW = 1_800_000_000;
const note = (raw: unknown) => stopNote(decodeGoOn(raw) ?? undefined, NOW * 1000);
const stop = { why: "limit", at_unix: NOW - 60, tries: 0 };

describe("a turn that failed", () => {
  it("says nothing without one, nor for a word this build does not know", () => {
    expect(note(undefined)).toBeNull();
    expect(note({ on: true })).toBeNull();
    expect(note({ on: true, stop: { ...stop, why: "later" } })).toBeNull();
    expect(decodeGoOn({ on: "yes", stop })).toBeNull();
  });

  it("offers what helps: to go on by itself, to leave it, to try again, or only a look", () => {
    const off = note({ on: false, stop: { ...stop, until_unix: NOW + 3600 } })!;
    expect(off.label).toMatch(/^Limit reached until .+/);
    expect(off.offer).toBe("on");
    const on = note({ on: true, stop: { ...stop, next_unix: NOW + 3660 } })!;
    expect(on.label).toMatch(/^Limit reached, goes on at .+/);
    expect(on.offer).toBe("off");
    expect(note({ on: true, stop: { ...stop, next_unix: NOW } })!.label).toBe("Limit reached, goes on soon");
    const gaveUp = note({ on: true, stop: { ...stop, why: "server", tries: 5 } })!;
    expect(gaveUp.text).toContain("5 times");
    expect(gaveUp.offer).toBe("again");
    expect(note({ on: true, stop: { ...stop, why: "other" } })!.offer).toBeNull();
  });
});
