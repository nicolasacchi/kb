import { describe, expect, it } from "vitest";
import type { ConvRow } from "../../api/generated/ConvRow";
import {
  captureFailureText,
  captureMtime,
  copyText,
  excerpt,
  filterRows,
  freshnessText,
  jumpHref,
  lastCaptureAgo,
  loadedCaption,
} from "./conversationRows";

const row = (n: number, over: Partial<ConvRow> = {}): ConvRow => ({
  n,
  id: `t-${String(n).padStart(12, "0")}`,
  ts: null,
  prompt: `prompt ${n}`,
  answer: `answer ${n}`,
  asks: [],
  commits: [],
  files_touched: 0,
  errors: 0,
  subagents: { n: 0, errors: 0 },
  ...over,
});
const ask = { kind: "ask", q: "Which?", options: ["a", "b"], answer: null, pending: true };

describe("filterRows", () => {
  const rows = [row(1), row(2, { asks: [ask] }), row(3, { answer: null })];
  it("all keeps everything", () => expect(filterRows(rows, "all").map((r) => r.n)).toEqual([1, 2, 3]));
  it("questions keeps rows with asks", () => expect(filterRows(rows, "questions").map((r) => r.n)).toEqual([2]));
  it("answers keeps rows with a non-null answer", () => expect(filterRows(rows, "answers").map((r) => r.n)).toEqual([1, 2]));
  it("an empty-string answer still counts as an answer", () =>
    expect(filterRows([row(4, { answer: "" })], "answers")).toHaveLength(1));
});

describe("filterRows bookmarks (CONV2)", () => {
  const rows = [row(1), row(2), row(3)];
  it("keeps only the rows whose turn id is bookmarked", () => {
    expect(filterRows(rows, "bookmarks", new Set([rows[2].id, rows[0].id])).map((r) => r.n)).toEqual([1, 3]);
  });
  it("without a bookmark set it keeps nothing", () => expect(filterRows(rows, "bookmarks")).toEqual([]));
});

describe("excerpt", () => {
  it("leaves short text alone and collapses whitespace", () => expect(excerpt("a  b\n c")).toBe("a b c"));
  it("cuts long text at a word edge with an ellipsis", () => {
    const out = excerpt("word ".repeat(100), 50);
    expect(out.endsWith("…")).toBe(true);
    expect(out.length).toBeLessThanOrEqual(51);
    expect(out).not.toMatch(/wor…$/);
  });
});

describe("freshness", () => {
  const T = 1_700_000_000;
  const at = (secs: number) => (T + secs) * 1000;
  it("parses unix seconds out of capture_gen", () => {
    expect(captureMtime(`${T}-12`)).toBe(T);
    expect(captureMtime("garbage")).toBeNull();
    expect(captureMtime("0-5")).toBeNull();
    expect(captureMtime("12-")).toBeNull();
  });
  it("scales just now / minutes / hours / days at the boundaries", () => {
    expect(freshnessText(`${T}-3`, at(0))).toBe("As of last capture, just now");
    expect(freshnessText(`${T}-3`, at(59))).toBe("As of last capture, just now");
    expect(freshnessText(`${T}-3`, at(60))).toBe("As of last capture, 1 min ago");
    expect(freshnessText(`${T}-3`, at(3599))).toBe("As of last capture, 59 min ago");
    expect(freshnessText(`${T}-3`, at(3600))).toBe("As of last capture, 1 h ago");
    expect(freshnessText(`${T}-3`, at(86_399))).toBe("As of last capture, 23 h ago");
    expect(freshnessText(`${T}-3`, at(86_400))).toBe("As of last capture, 1 d ago");
  });
  it("a capture time in the future clamps to just now; unparsable says so", () => {
    expect(freshnessText(`${T}-3`, at(-500))).toBe("As of last capture, just now");
    expect(freshnessText("nope", at(0))).toBe("Capture time unknown");
  });
});

describe("loadedCaption / copyText / jumpHref", () => {
  it("the loaded caption names N of M, never fewer than N", () => {
    expect(loadedCaption(100, 250)).toBe("100 of 250 turns loaded");
    expect(loadedCaption(3, 3)).toBe("3 of 3 turns loaded");
    expect(loadedCaption(4, 3)).toBe("4 of 4 turns loaded");
  });
  it("copy text is prompt, blank line, answer; prompt alone without an answer", () => {
    expect(copyText(row(1))).toBe("prompt 1\n\nanswer 1");
    expect(copyText(row(1, { answer: null }))).toBe("prompt 1");
  });
  it("the jump href carries the verbatim t- id and encodes the path", () => {
    expect(jumpHref("kb one", "sessions/a b/x.html", "t-0123456789ab")).toBe(
      "/a/kb%20one/sessions/a%20b/x.html?turn=t-0123456789ab",
    );
  });
});

describe("CAPFIX failure footer texts", () => {
  const T0 = 1_700_000_000;
  const nowAt = (secs: number) => (T0 + secs) * 1000;
  it("lastCaptureAgo scales like the freshness text and says so when unparsable", () => {
    expect(lastCaptureAgo(`${T0}-3`, nowAt(10))).toBe("Last capture just now");
    expect(lastCaptureAgo(`${T0}-3`, nowAt(720))).toBe("Last capture 12 min ago");
    expect(lastCaptureAgo(`${T0}-3`, nowAt(7300))).toBe("Last capture 2 h ago");
    expect(lastCaptureAgo("nope", nowAt(0))).toBe("Last capture time unknown");
  });
  it("names the over-cap refusal, any other refusal and a failure", () => {
    const gen = `${T0}-3`;
    expect(captureFailureText({ state: "refused", reason: "over_cap" }, gen, nowAt(720))).toBe(
      "Capture refused: transcript over the cap and could not be segmented. Last capture 12 min ago",
    );
    expect(captureFailureText({ state: "refused" }, gen, nowAt(720))).toBe("Capture refused. Last capture 12 min ago");
    expect(captureFailureText({ state: "failed", reason: "timeout" }, gen, nowAt(60))).toBe("Capture failed. Last capture 1 min ago");
  });
  it("freshnessText itself is unchanged", () => {
    expect(freshnessText(`${T0}-3`, nowAt(120))).toBe("As of last capture, 2 min ago");
  });
});
