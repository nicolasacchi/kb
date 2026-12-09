import { describe, expect, it } from "vitest";
import { storageQueueTone } from "./Overview";

describe("storageQueueTone", () => {
  it("reaches err above 90% (the old order returned warn)", () => {
    expect(storageQueueTone(950, 1000)).toBe("err");
  });
  it("warns above 50%, strictly greater at each boundary", () => {
    expect(storageQueueTone(600, 1000)).toBe("warn");
    expect(storageQueueTone(900, 1000)).toBe("warn");
    expect(storageQueueTone(500, 1000)).toBe("ok");
  });
  it("is ok when low and undefined without a cap", () => {
    expect(storageQueueTone(100, 1000)).toBe("ok");
    expect(storageQueueTone(0, 0)).toBeUndefined();
  });
});
