// What the To review page lists, what a card takes from a conversation, and when the hub's "finished" mark goes and
// comes back. Pure.
import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { mkLive, mkTerm, ordered } from "../hub/switchTestKit";
import { buildHubUrl, parseHubUrl } from "../hub/termHub";
import { lastExchange } from "./lastAnswer";
import { changedFiles } from "./turnFiles";
import { REVIEW_PATH, settleMarks } from "./reviewModel";

const says = (text: string): Item => ({ item: "Prose", text });
const call = (o: Partial<Extract<Item, { item: "ToolCall" }>>): Item =>
  ({
    item: "ToolCall",
    name: "Read",
    kind: "file",
    headline: "",
    input_view: { kind: "Small", pretty: "" },
    result: { preview: "", is_error: false, raw: "" },
    unpaired: false,
    path_for_link: null,
    ...o,
  }) as Item;

describe("the page's address", () => {
  it("names no terminal, whoever reads it", () => {
    expect(parseHubUrl(REVIEW_PATH, "").id).toBeNull();
    const last = REVIEW_PATH.slice(REVIEW_PATH.lastIndexOf("/") + 1);
    expect(buildHubUrl({ id: last })).toBe("/terminals");
  });
});

describe("the last exchange", () => {
  it("begins with the last prompt that has words: a notice in between is no prompt, and what came after it belongs to it", () => {
    const turns = [
      mkTurn(0, { items: [says("older prompt")] }),
      mkTurn(1, { role: "assistant", items: [says("older answer")] }),
      mkTurn(2, { items: [says("the prompt")] }),
      mkTurn(3, { role: "assistant", items: [says("first")] }),
      mkTurn(4, { items: [{ item: "SystemReminder", preview: "a task ended" }] }),
      mkTurn(5, { role: "assistant", items: [says("second")] }),
    ];
    const got = lastExchange(turns);
    expect(got.prompt).toBe("the prompt");
    expect(got.answers.map((t) => t.ordinal)).toEqual([3, 5]);
  });

  it("has no prompt when that is further up", () => {
    const got = lastExchange([mkTurn(8, { role: "assistant" }), mkTurn(9, { role: "assistant" })]);
    expect(got.prompt).toBeNull();
    expect(got.answers).toHaveLength(2);
    expect(lastExchange([])).toEqual({ prompt: null, answers: [] });
  });
});

describe("the changed files", () => {
  it("are those edited or written, once each; one only read and one whose edit failed are not", () => {
    const diff = { view: "diff" as const, path: "/w/c.rs", hunks: [], added: 1, removed: 0, synthesized: false, truncated: false };
    const turns = [
      mkTurn(1, {
        role: "assistant",
        items: [
          call({ name: "Read", path_for_link: "/w/read.rs" }),
          call({ name: "Write", path_for_link: "/w/a.rs" }),
          call({ name: "Edit", path_for_link: "/w/failed.rs", result: { preview: "", is_error: true, raw: "" } }),
        ],
      }),
      mkTurn(2, { role: "assistant", items: [call({ name: "Edit", path_for_link: "/w/a.rs" }), call({ name: "patch", view: diff })] }),
    ];
    expect(changedFiles(turns)).toEqual(["/w/a.rs", "/w/c.rs"]);
  });
});

describe("settleMarks", () => {
  const FIN = { asks: false, finishedUnseen: true };
  const rows = (o: Parameters<typeof mkLive>[1]) => ordered([mkTerm("a")], [mkLive("s-a", o)]);
  const idle = rows({ state: "waiting", since_unix: 100 });
  const looked = (secs: number) => new Map([["s-a", { at: secs * 1000 }]]);

  it("takes the mark back once the end was looked at, and keeps it away while the agent works on", () => {
    const seen = new Map<string, number>();
    expect(settleMarks({ a: FIN }, seen, idle, looked(50))).toBeNull();
    expect(settleMarks({ a: FIN }, seen, idle, looked(150))).toEqual({});
    // The notifier still holds its mark and writes it again with every change.
    expect(settleMarks({ a: FIN }, seen, rows({ state: "working", since_unix: 160 }), looked(150))).toEqual({});
    expect(settleMarks({ a: { asks: true, finishedUnseen: true } }, seen, rows({ state: "working", blocked: true, since_unix: 160 }), looked(150))).toEqual({
      a: { asks: true, finishedUnseen: false },
    });
    // The next end is news again.
    expect(settleMarks({ a: FIN }, seen, rows({ state: "waiting", since_unix: 200 }), looked(150))).toBeNull();
    expect(seen.size).toBe(0);
  });

  it("brings it back when the look is taken back, and invents none for an end it did not hide", () => {
    const seen = new Map<string, number>();
    settleMarks({ a: FIN }, seen, idle, looked(150));
    expect(settleMarks({}, seen, idle, new Map())).toEqual({ a: FIN });
    expect(settleMarks({}, new Map(), idle, new Map())).toBeNull();
    // Hidden once, and a later end came while the terminal was in sight: nothing to bring back.
    const other = new Map([["a", 100]]);
    expect(settleMarks({}, other, rows({ state: "waiting", since_unix: 200 }), looked(150))).toBeNull();
  });

  it("forgets a terminal that is gone", () => {
    const seen = new Map([["gone", 100]]);
    expect(settleMarks({}, seen, idle, looked(150))).toBeNull();
    expect(seen.size).toBe(0);
  });
});
