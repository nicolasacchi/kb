// What the list "For you" has. Pure; every name is invented.
import { describe, expect, it } from "vitest";
import type { Item } from "../../api/generated/Item";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import type { Turn } from "../../api/generated/Turn";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { folderPaths, forYou, joinTurns, turnFiles, type ForYouSources } from "./forYou";

const BEGAN = 1_000_000;
const iso = (secs: number): string => new Date(secs * 1000).toISOString();
const says = (text: string): Item => ({ item: "Prose", text });
const call = (name: string, path: string): Item =>
  ({ item: "ToolCall", name, kind: "other", headline: "", input_view: { kind: "Small", pretty: "" }, result: { preview: "", is_error: false, raw: "" }, unpaired: false, path_for_link: path }) as Item;
const hash = (n: number): string => n.toString(16).padStart(64, "0");
const image = (n: number): Item => ({ item: "Image", mime: "image/png", sha256: hash(n), inline_bytes: null, width: null, height: null });
let n = 0;
/** One prompt, and what the agent did after it, a minute long. */
const turn = (at: number, items: Item[], answer = ""): Turn[] => {
  n += 10;
  return [
    mkTurn(n, { role: "human", ts: iso(at), items: [says("do it")] }),
    mkTurn(n + 1, { role: "assistant", ts: iso(at + 1), items }),
    mkTurn(n + 2, { role: "assistant", ts: iso(at + 60), items: answer === "" ? [] : [says(answer)] }),
  ];
};
const file = (path: string, at = BEGAN + 30) => ({ path, name: path.slice(path.lastIndexOf("/") + 1), bytes: 10, mtime_unix: at });
const recent = (...entries: ReturnType<typeof file>[]): TermRecentAnswer => ({ since_unix: BEGAN - 5000, entries, truncated: false, skipped: 0 });
const doc = (id: string, o: Partial<SessionMemoryHit> = {}): SessionMemoryHit => ({ id, kb: "notes", title: `Title ${id}`, path: `/kb/${id}.html`, source_relative: `${id}.html`, mtime_unix: BEGAN, ...o });
const list = (turns: Turn[], o: Partial<ForYouSources> = {}) => forYou({ cwd: "/w", turns: turnFiles(turns), stored: true, recent: recent(), docs: [], ...o });
const names = (turns: Turn[], o: Partial<ForYouSources> = {}): string[] => list(turns, o).map((r) => r.name);

describe("what the agent made and named", () => {
  it("a page it wrote and names is there; one it does not name, and code, are not", () => {
    const turns = turn(BEGAN, [call("Write", "/w/report.html"), call("Write", "/w/draft.html"), call("Write", "/w/run.py")], "Look at report.html. I ran run.py.");
    expect(names(turns, { recent: recent(file("report.html"), file("draft.html"), file("run.py")) })).toEqual(["report.html"]);
  });

  it("an edited file is a change, also when it is named", () => {
    const turns = turn(BEGAN, [call("Edit", "/w/README.md")], "I updated README.md.");
    expect(names(turns, { recent: recent(file("README.md")) })).toEqual([]);
  });

  it("a chart a script made in that turn is there; one from before it is not", () => {
    const turns = turn(BEGAN, [call("Bash", "")], "The charts are sales.png and old.png.");
    expect(names(turns, { recent: recent(file("sales.png"), file("old.png", BEGAN - 5)) })).toEqual(["sales.png"]);
  });

  it("a.md is no mention of data.md", () => {
    const turns = turn(BEGAN, [], "See data.md.");
    expect(names(turns, { recent: recent(file("a.md"), file("data.md")) })).toEqual(["data.md"]);
  });

  it("a named file that is gone is left out", () => {
    const turns = turn(BEGAN, [call("Write", "/w/tmp.html")], "I wrote tmp.html.");
    expect(names(turns, { recent: recent() })).toEqual([]);
  });

  it("what an earlier turn made stays, the newest first; two of one name have their folders", () => {
    const turns = [...turn(BEGAN, [call("Write", "/w/a/x.html")], "a/x.html is ready"), ...turn(BEGAN + 100, [call("Write", "/w/b/x.html")], "b/x.html is ready")];
    expect(names(turns, { recent: recent(file("a/x.html"), file("b/x.html", BEGAN + 130)) })).toEqual(["b/x.html", "a/x.html"]);
  });

  it("without the terminal's folder only kb and pictures of tools are there", () => {
    const turns = turn(BEGAN, [call("Write", "/w/report.html")], "Look at report.html.");
    expect(names(turns, { cwd: undefined, docs: [doc("d")] })).toEqual(["Title d"]);
  });
});

describe("pictures and documents", () => {
  it("a picture a tool made is there, one it only looked at is not; nothing where the program keeps none", () => {
    const turns = turn(BEGAN, [call("generate_image", ""), image(1), call("Read", "/w/seen.png"), image(2)]);
    expect(list(turns).map((r) => r.key)).toEqual([`shown:${hash(1)}`]);
    expect(names(turns, { stored: false })).toEqual([]);
  });

  it("more than three pictures of one turn are one row", () => {
    const shots = Array.from({ length: 24 }, (_, i) => file(`shots/p${i}.png`, BEGAN + 2 + i));
    const rows = list(turn(BEGAN, [call("Bash", "")], "The pictures are in `shots/`."), { recent: recent(...shots) });
    expect(rows).toMatchObject([{ kind: "pictures", name: "24 pictures" }]);
    expect(folderPaths(rows).size).toBe(24);
    expect(names(turn(BEGAN, [call("Bash", "")], "The pictures are in `shots/`."), { recent: recent(...shots.slice(0, 3)) })).toHaveLength(3);
  });

  it("a file that is a document in kb too is one row, the document", () => {
    const turns = turn(BEGAN, [call("Write", "/w/kb/plan.html")], "The plan is plan.html.");
    expect(list(turns, { recent: recent(file("kb/plan.html")), docs: [doc("plan", { path: "/w/kb/plan.html" })] })).toMatchObject([{ kind: "kb", name: "Title plan" }]);
  });
});

it("a later read of the end takes the place of the same turns, and adds the new ones", () => {
  const first = turn(BEGAN, [], "a.md");
  const last = turn(BEGAN + 100, [], "b.md");
  const all = turnFiles(first);
  // The end was cut in the middle of the first turn: what the whole read knows of it stays.
  const joined = joinTurns(all, turnFiles([...first.slice(1), ...last]));
  expect(joined.map((t) => t.answer)).toEqual(["a.md", "b.md"]);
  expect(joined[0]).toBe(all[0]);
});
