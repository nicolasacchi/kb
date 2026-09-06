import { describe, expect, it } from "vitest";
import { prExternalUrl } from "./PrChip";

describe("prExternalUrl", () => {
  it("builds a github.com PR URL from an owner/name slug + number", () => {
    expect(prExternalUrl("acme/tide-table", 417)).toBe(
      "https://github.com/acme/tide-table/pull/417",
    );
  });

  it("is null when the slug is absent", () => {
    expect(prExternalUrl(undefined, 417)).toBeNull();
  });

  it("is null when the PR number is absent", () => {
    expect(prExternalUrl("owner/repo", undefined)).toBeNull();
  });

  it("is null for the degraded 'unknown' slug (non-GitHub origin)", () => {
    expect(prExternalUrl("unknown", 1)).toBeNull();
  });

  it("is null for a raw origin URL slug (not a real owner/name pair)", () => {
    expect(prExternalUrl("https://git.example.com/x.git", 1)).toBeNull();
  });
});
