import { describe, expect, it } from "vitest";
import { isNoEmbeddingModelError, kbHasNoEmbeddingModel } from "./searchControls";

describe("isNoEmbeddingModelError", () => {
  it("recognises the daemon's refusal and nothing else", () => {
    expect(isNoEmbeddingModelError("Bad Request: kb 'x' has no embedding_model configured")).toBe(true);
    expect(isNoEmbeddingModelError("network down")).toBe(false);
    expect(isNoEmbeddingModelError(null)).toBe(false);
  });
});

describe("kbHasNoEmbeddingModel", () => {
  const kbs = [
    { name: "a", embedding_model: null },
    { name: "b", embedding_model: "bge-small" },
  ];
  it("single-kb scope reads the active kb's model up front", () => {
    expect(kbHasNoEmbeddingModel(kbs, "one", "a")).toBe(true);
    expect(kbHasNoEmbeddingModel(kbs, "one", "b")).toBe(false);
  });
  it("unknown kb or empty listing is not proof of no model", () => {
    expect(kbHasNoEmbeddingModel(kbs, "one", "zzz")).toBe(false);
    expect(kbHasNoEmbeddingModel([], "one", "a")).toBe(false);
    expect(kbHasNoEmbeddingModel([], "all", undefined)).toBe(false);
  });
  it("federated scope disables only when no kb has a model", () => {
    expect(kbHasNoEmbeddingModel(kbs, "all", undefined)).toBe(false);
    expect(kbHasNoEmbeddingModel([kbs[0]], "all", undefined)).toBe(true);
  });
});
