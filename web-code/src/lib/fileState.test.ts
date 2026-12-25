import { describe, expect, it } from "vitest";
import { ApiError } from "../api/client";
import { fileName, fileProblem, fileProblemText } from "./fileState";

describe("fileProblem", () => {
  it("tells a missing repo from a missing file", () => {
    expect(fileProblem(new ApiError(404, 'no such repo: "demo"'))).toBe("no-repo");
    expect(fileProblem(new ApiError(404, "src/a.rs: not found in the working tree"))).toBe("no-file");
  });

  it("only a failure that may pass is worth another try", () => {
    expect(fileProblem(new ApiError(400, "bad path"))).toBe("refused");
    expect(fileProblem(new ApiError(503, "starting"))).toBe("failed");
    expect(fileProblem(new TypeError("Failed to fetch"))).toBe("failed");
  });
});

describe("fileProblemText", () => {
  it("names the ref a file is missing at", () => {
    const at = { repo: "demo", path: "src/a.rs", ref: "v1" };
    expect(fileProblemText("no-file", at, "").reason).toBe("src/a.rs does not exist at v1.");
    expect(fileProblemText("no-file", { ...at, ref: undefined }, "").reason).toContain("working tree");
  });

  it("keeps the server's own words when it refuses", () => {
    expect(fileProblemText("refused", { repo: "demo", path: "a" }, "bad path").reason).toBe("bad path");
  });
});

describe("fileName", () => {
  it("is the last segment", () => {
    expect(fileName("src/lib/a.rs")).toBe("a.rs");
    expect(fileName("a.rs")).toBe("a.rs");
  });
});
