// SNOOZE: surfaced, never scored. No ranking, lane or sort module under lib/ reads snooze state: the Now band's
// bucketing and ordering are snooze-blind, so a snooze can only ever quiet an attention surface.
// The same for "Not now" on the Memory page (memoryLater.ts).
import { describe, expect, it } from "vitest";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(path: string, enc: "utf8"): string;
  readdirSync(path: string): string[];
};
const dir = decodeURIComponent(new URL("./", import.meta.url).pathname);

describe("snooze is not a ranking input", () => {
  it("no non-test module under lib/ imports or names the snooze store, and the lane module is snooze-blind", () => {
    const files = fs
      .readdirSync(dir)
      .filter((f) => /\.tsx?$/.test(f) && !/\.test\./.test(f) && !/^snooze/.test(f));
    expect(files).toContain("liveSessionLanes.ts");
    for (const f of files) {
      const src = fs.readFileSync(dir + f, "utf8");
      expect(src, f).not.toMatch(/snooze/i);
      expect(src, f).not.toMatch(/memoryLater/);
    }
  });
});
