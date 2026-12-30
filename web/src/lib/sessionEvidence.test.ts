// OL IDEA3 — the pure copy and layout helpers around the server's evidence
// sentences.
import { describe, expect, it } from "vitest";
import {
  CHECKS_CAPTION,
  checkWhen,
  ignoredEditsNote,
  notNamedLine,
  segmentCaption,
} from "./sessionEvidence";

describe("captions and lines", () => {
  it("states what the evidence can and cannot see", () => {
    expect(CHECKS_CAPTION).toBe(
      "From this session's main transcript: edits are Edit/Write tool calls (edits made through Bash or by subagents are not seen); checks are a fixed list of test, lint and build commands.",
    );
  });

  it("counts the edits it ignored", () => {
    expect(ignoredEditsNote(0)).toBe("");
    expect(ignoredEditsNote(1)).toBe(" · 1 edit to agent or scratch files not counted");
    expect(ignoredEditsNote(4)).toBe(" · 4 edits to agent or scratch files not counted");
    expect(ignoredEditsNote(Number.NaN)).toBe("");
  });

  it("captions a segmented session's part, and only that", () => {
    expect(segmentCaption(2, 3)).toBe("part 2 of 3: this part's checks and edits only");
    expect(segmentCaption(undefined, 2)).toBe("part 1 of 2: this part's checks and edits only");
    expect(segmentCaption(undefined, undefined)).toBeNull();
    expect(segmentCaption(1, 1)).toBeNull();
  });

  it("names the edits the closing text never mentions", () => {
    expect(notNamedLine(["a.rs", "b.ts"], 2)).toBe("Not named in the closing text: a.rs, b.ts");
    expect(notNamedLine(["a.rs", "b.ts"], 5)).toBe(
      "Not named in the closing text: a.rs, b.ts (+3 more)",
    );
    expect(notNamedLine([], 0)).toBeNull();
    expect(notNamedLine(undefined, undefined)).toBeNull();
  });

  it("places a check before or after the last edit", () => {
    expect(checkWhen({ after_last_edit: true })).toBe("after the last edit");
    expect(checkWhen({ after_last_edit: false })).toBe("before the last edit");
    expect(checkWhen({})).toBe("");
  });
});
