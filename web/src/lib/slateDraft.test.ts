// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  clearSlateDraft,
  readSlateDraft,
  slateDraftSlot,
  writeSlateDraft,
  type SlateDraftFields,
} from "./slateDraft";

const fields = (over: Partial<SlateDraftFields> = {}): SlateDraftFields => ({
  kind: "idea",
  line: "",
  body: "",
  topic: "",
  subject: "",
  failed: "",
  refs: "",
  to: "any",
  ...over,
});

afterEach(() => localStorage.clear());

describe("slate drafts", () => {
  it("a new post, an answer and a rewrite are kept apart, and so are two slates", () => {
    writeSlateDraft("demo", undefined, fields({ line: "new" }));
    writeSlateDraft("demo", { kind: "answer", re: 5 }, fields({ kind: "answer", line: "yes" }));
    writeSlateDraft("demo", { kind: "found", supersedes: 5 }, fields({ kind: "found", line: "again" }));
    expect(readSlateDraft("demo", undefined)?.line).toBe("new");
    expect(readSlateDraft("demo", { kind: "answer", re: 5 })?.line).toBe("yes");
    expect(readSlateDraft("demo", { kind: "found", supersedes: 5 })?.line).toBe("again");
    expect(readSlateDraft("other", undefined)).toBeNull();
  });

  it("keeps nothing for a form without words, and drops what was there", () => {
    writeSlateDraft("demo", undefined, fields({ line: "x" }));
    writeSlateDraft("demo", undefined, fields({ to: "you" }));
    expect(readSlateDraft("demo", undefined)).toBeNull();
  });

  it("clears by the body that was sent", () => {
    writeSlateDraft("demo", { kind: "take", re: 9 }, fields({ kind: "take", line: "mine" }));
    clearSlateDraft("demo", { kind: "take", re: 9 });
    expect(readSlateDraft("demo", { kind: "take", re: 9 })).toBeNull();
  });

  it("reads a torn value as no draft", () => {
    localStorage.setItem(
      `kb-draft/1:slate:demo:${slateDraftSlot(undefined)}`,
      JSON.stringify({ text: "{not json", savedAt: Date.now() }),
    );
    expect(readSlateDraft("demo", undefined)).toBeNull();
  });
});
