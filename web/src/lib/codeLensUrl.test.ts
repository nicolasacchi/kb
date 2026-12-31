import { describe, expect, it } from "vitest";
import { codeCompareUrl, codeReaderUrl } from "./codeLensUrl";

// The addresses are those of web-code's `compareUrl` and `codeUrl` (web-code/src/lib/codeUrl.test.ts pins the same).
describe("addresses in kb-code", () => {
  it("a comparison from the point where a branch began", () => {
    expect(codeCompareUrl("https://code.example/", "kb", "main", "feature")).toBe("https://code.example/r/kb/~compare?from=main&to=feature&dots=3");
    expect(codeCompareUrl("https://code.example", "my repo", "origin/main", "fix/a&b")).toBe("https://code.example/r/my%20repo/~compare?from=origin%2Fmain&to=fix%2Fa%26b&dots=3");
  });

  it("a file of a branch: the ref comes before the line", () => {
    expect(codeReaderUrl("https://code.example", "kb", "src/a.rs", 4, "fix/a")).toBe("https://code.example/r/kb/src/a.rs?ref=fix%2Fa&line=4");
    expect(codeReaderUrl("https://code.example", "kb", "src/a.rs", null, "fix/a")).toBe("https://code.example/r/kb/src/a.rs?ref=fix%2Fa");
    expect(codeReaderUrl("https://code.example", "kb", "src/a.rs", 4)).toBe("https://code.example/r/kb/src/a.rs?line=4");
  });
});
