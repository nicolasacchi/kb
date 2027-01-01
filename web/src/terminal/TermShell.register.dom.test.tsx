// @vitest-environment jsdom
// CONVRAIL req 3: the shell itself imports the registration site (no mock), so
// deleting that import fails here rather than only in Playwright.
import { describe, expect, it } from "vitest";
import { TermShell } from "./TermShell";
import { railTabs } from "./rail/registry";

describe("TermShell registration", () => {
  it("importing the shell registers the real Conversation tab", () => {
    expect(typeof TermShell).toBe("function");
    expect(railTabs().some((t) => t.id === "conversation")).toBe(true);
  });

  it("importing the shell registers the Now tab with its live number and that of the closed panel", () => {
    const now = railTabs().find((t) => t.id === "now");
    expect(now?.label).toBe("Now");
    expect(typeof now?.useBadge).toBe("function");
    expect(typeof now?.useQuestions).toBe("function");
  });

  it("importing the shell registers the Files tab", () => {
    expect(railTabs().find((t) => t.id === "files")?.label).toBe("Files");
  });
});
