// @vitest-environment jsdom
// OMP-CONV - the one capability table, and the strings that moved onto it.

import { describe, expect, it } from "vitest";
import { agentName, harnessCaps } from "./harnessCaps";
import { BLOCKED_FOOTER, blockedFooter } from "./convview/convState";
import { PHONE_CONV_BLOCKED_TEXT, phoneBlockedText } from "./phone/usePhoneConvView";

describe("harnessCaps", () => {
  it("claude: auto-open and the background guard", () => {
    expect(harnessCaps("claude")).toEqual({ convAutoOpen: true, backgroundGuard: true });
  });
  it("omp: auto-open, no background guard", () => {
    expect(harnessCaps("omp")).toEqual({ convAutoOpen: true, backgroundGuard: false });
  });
  it.each(["codex", "grok", "opencode", "unknown", "", "constructor", "toString"])("%j has no capability", (h) => {
    expect(harnessCaps(h)).toEqual({ convAutoOpen: false, backgroundGuard: false });
  });
});

describe("harnessCaps renderer (FSR2)", () => {
  it("a fullscreen Claude never auto-opens the Conversation view; the guard stays", () => {
    expect(harnessCaps("claude", "fullscreen")).toEqual({ convAutoOpen: false, backgroundGuard: true });
  });
  it("classic and absent are the unchanged row", () => {
    expect(harnessCaps("claude", "classic")).toEqual(harnessCaps("claude"));
    expect(harnessCaps("claude", undefined)).toEqual({ convAutoOpen: true, backgroundGuard: true });
  });
  it("another harness gains no capability from a renderer", () => {
    expect(harnessCaps("omp", "fullscreen")).toEqual({ convAutoOpen: false, backgroundGuard: false });
    expect(harnessCaps("codex", "fullscreen")).toEqual({ convAutoOpen: false, backgroundGuard: false });
  });
});

describe("agentName", () => {
  it("names the running agent", () => {
    expect(agentName("claude")).toBe("Claude");
    expect(agentName("omp")).toBe("omp");
    expect(agentName("codex")).toBe("The agent");
    expect(agentName("")).toBe("The agent");
    expect(agentName("constructor")).toBe("The agent");
  });
});

describe("blocked texts", () => {
  it("claude's strings are today's literals", () => {
    expect(blockedFooter("claude")).toBe("Claude is waiting for you in the terminal");
    expect(phoneBlockedText("claude")).toBe("Claude is waiting for you in the terminal.");
    expect(BLOCKED_FOOTER).toBe("Claude is waiting for you in the terminal");
    expect(PHONE_CONV_BLOCKED_TEXT).toBe("Claude is waiting for you in the terminal.");
  });
  it("omp and an unknown harness name themselves", () => {
    expect(blockedFooter("omp")).toBe("omp is waiting for you in the terminal");
    expect(phoneBlockedText("omp")).toBe("omp is waiting for you in the terminal.");
    expect(blockedFooter("codex")).toBe("The agent is waiting for you in the terminal");
  });
});
