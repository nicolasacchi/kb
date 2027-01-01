import { describe, expect, it } from "vitest";
import type { TailTurnWire } from "../../api/convTail";
import type { ConvRow } from "../../api/generated/ConvRow";
import { lastWords } from "./lastWords";

const turn = (role: "human" | "assistant", items: TailTurnWire["items"], sidechain = false): TailTurnWire => ({
  id: "t",
  ordinal: 1,
  role,
  ts: "2026-12-31T10:00:00Z",
  sidechain,
  agent_id: null,
  items,
  raw_lines: [],
  provisional: false,
  stable: true,
});
const saved = { prompt: "old message", answer: "old answer", ts: null } as ConvRow;

describe("lastWords", () => {
  it("takes the newest message and answer, and leaves a helper's turns out", () => {
    const got = lastWords(
      [
        turn("human", [{ item: "Prose", text: "first" }]),
        turn("assistant", [{ item: "Prose", text: "answer to first" }]),
        turn("human", [{ item: "Prose", text: "second" }]),
        turn("assistant", [{ item: "Prose", text: "answer to second" }]),
        turn("assistant", [{ item: "Prose", text: "a helper speaks" }], true),
      ],
      saved,
      undefined,
    );
    expect(got.message?.text).toBe("second");
    expect(got.answer).toBe("answer to second");
  });

  it("gives no old answer to a new message", () => {
    const got = lastWords([turn("assistant", [{ item: "Prose", text: "before" }]), turn("human", [{ item: "Prose", text: "new" }])], saved, undefined);
    expect(got.answer).toBeNull();
  });

  it("takes the capture's words where the tail holds none", () => {
    expect(lastWords([], saved, "last line")).toEqual({ message: { text: "old message", at: null }, answer: "old answer", doing: null });
    expect(lastWords([], undefined, "last line").answer).toBe("last line");
  });
});
