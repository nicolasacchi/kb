import { describe, expect, it } from "vitest";
import { searchMode } from "./searchControls";

describe("searchMode", () => {
  it("without a mode in the address: hybrid, or keyword where the kb has no model", () => {
    expect(searchMode(null, false)).toBe("hybrid");
    expect(searchMode(null, true)).toBe("keyword");
    expect(searchMode("nonsense", true)).toBe("keyword");
  });

  it("an address that names a mode gets it, so a shared link says why it is refused", () => {
    expect(searchMode("hybrid", true)).toBe("hybrid");
    expect(searchMode("semantic", false)).toBe("semantic");
  });
});
