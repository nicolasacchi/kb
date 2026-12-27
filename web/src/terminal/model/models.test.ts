import { describe, expect, it } from "vitest";
import { canSwitch, currentChoice, modelChoices, switchLine } from "./models";

const live = (harness: string, model: string, provider?: string) => ({ harness, status: { model, ...(provider ? { provider } : {}) } });

describe("switchLine", () => {
  it("is the tool's own command, and nothing for a tool without one", () => {
    expect(switchLine("claude", "opus")).toBe("/model opus");
    expect(switchLine("omp", "openai-codex/gpt-6-luna:high")).toBe("/switch openai-codex/gpt-6-luna:high");
    expect(switchLine("codex", "opus")).toBeNull();
    expect(canSwitch("constructor")).toBe(false);
  });
  it("takes a name alone: nothing that would be more than one word, or a line of its own", () => {
    for (const bad of ["", "opus high", "opus\n/clear", "-x", "/clear", "x".repeat(200)]) expect(switchLine("omp", bad), bad).toBeNull();
  });
});

describe("modelChoices", () => {
  it("has the families, then what was used here, then what omp was seen on, each model once", () => {
    const past = [
      { harness: "omp", model: "gpt-6-luna" },
      { harness: "omp", model: "lumo-max" },
      { harness: "claude", model: "claude-opus-5-6" },
    ];
    const rows = [live("omp", "gpt-6-luna", "openai-codex"), live("omp", "Some Display Name"), live("claude", "claude-haiku-5-5")];
    expect(modelChoices("omp", ["x-ai/grok-6"], rows, past)).toEqual([
      "fable",
      "opus",
      "sonnet",
      "haiku",
      "x-ai/grok-6",
      "openai-codex/gpt-6-luna",
      "lumo-max",
    ]);
    expect(modelChoices("claude", [], rows, past)).toEqual(["fable", "opus", "sonnet", "haiku"]);
    // The families are names of Claude's: another maker's tool does not know them.
    expect(modelChoices("codex", ["gpt-6"], rows, past)).toEqual(["gpt-6"]);
  });
});

describe("currentChoice", () => {
  it("is the model by its name, with or without its provider, and its family when it is not listed", () => {
    const choices = ["opus", "sonnet", "anthropic/claude-opus-5-6", "openai-codex/gpt-6-luna"];
    expect(currentChoice(choices, "claude-opus-5-6")).toBe("anthropic/claude-opus-5-6");
    expect(currentChoice(choices, "gpt-6-luna")).toBe("openai-codex/gpt-6-luna");
    expect(currentChoice(choices, "Opus 5.5")).toBe("opus");
    expect(currentChoice(choices, "lumo-max")).toBeUndefined();
    expect(currentChoice(choices, undefined)).toBeUndefined();
  });
});
