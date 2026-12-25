import { describe, expect, it } from "vitest";
import type { ScopesOut } from "../../api/types";
import { facetRailUseful } from "./FacetRail";

const scopes = (s: Record<string, string[]>) => ({ scopes: s }) as unknown as ScopesOut;

describe("facetRailUseful", () => {
  it("draws no rail that could only say what it cannot do", () => {
    expect(facetRailUseful(false, undefined)).toBe(false);
    expect(facetRailUseful(false, scopes({}))).toBe(false);
    // Two patterns do not fit one clause, so this scope is a refusal.
    expect(facetRailUseful(false, scopes({ both: ["src/**", "lib/**"] }))).toBe(false);
  });

  it("draws it for facets and for a scope that can be picked", () => {
    expect(facetRailUseful(true, undefined)).toBe(true);
    expect(facetRailUseful(false, scopes({ src: ["src/**"] }))).toBe(true);
  });
});
