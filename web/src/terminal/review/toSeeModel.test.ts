// Which entries the row "To see" has, and that each of them is of this turn. Pure; every name is invented.
import { describe, expect, it } from "vitest";
import type { FsRecentEntry } from "../../api/generated/FsRecentEntry";
import type { Item } from "../../api/generated/Item";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import type { TermRecentAnswer } from "../../api/generated/TermRecentAnswer";
import type { Turn } from "../../api/generated/Turn";
import { mkTurn } from "../convview/convTurnsFixture.testutil";
import { pathIn, SEE_MAX, toSee, type SeeSources } from "./toSeeModel";

const BEGAN = 1_000_000;
const ENDED = BEGAN + 600;
const iso = (secs: number): string => new Date(secs * 1000).toISOString();
const says = (text: string): Item => ({ item: "Prose", text });
const call = (name: string, o: Partial<Extract<Item, { item: "ToolCall" }>> = {}): Item =>
  ({ item: "ToolCall", name, kind: "other", headline: "", input_view: { kind: "Small", pretty: "" }, result: { preview: "", is_error: false, raw: "" }, unpaired: false, path_for_link: null, ...o }) as Item;
const write = (path: string): Item => call("Write", { path_for_link: path });
const hash = (n: number): string => n.toString(16).padStart(64, "0");
const image = (n: number): Item => ({ item: "Image", mime: "image/png", sha256: hash(n), inline_bytes: null, width: null, height: null });
/** The agent reads the picture `n` from `path`. */
const look = (path: string, n: number): Item[] => [call("Read", { path_for_link: path }), image(n)];
const turn = (items: Item[], at: number | null = BEGAN): Turn => mkTurn(1, { role: "assistant", ts: at === null ? null : iso(at), items });
const file = (path: string, at = BEGAN + 60, bytes = 10): FsRecentEntry => ({ path, name: path.slice(path.lastIndexOf("/") + 1), bytes, mtime_unix: at });
const recent = (entries: FsRecentEntry[], o: Partial<TermRecentAnswer> = {}): TermRecentAnswer => ({ since_unix: BEGAN - 5000, entries, truncated: false, skipped: 0, ...o });
const doc = (id: string, at: number, o: Partial<SessionMemoryHit> = {}): SessionMemoryHit => ({ id, kb: "notes", title: `Title ${id}`, path: `/kb/notes/${id}.html`, source_relative: `${id}.html`, mtime_unix: at, ...o });
const see = (o: Partial<SeeSources>) => toSee({ cwd: "/w", finished: ENDED, turns: [turn([])], stored: true, recent: recent([]), docs: [], ...o });
const names = (o: Partial<SeeSources>): string[] => see(o).map((e) => e.name);

describe("of this turn", () => {
  it("a file the agent wrote is, also when it is too deep for the listing; one it only read or failed to write is not", () => {
    const turns = [
      turn([write("/w/a.md"), write("/w/a/b/c/deep.svg"), call("Read", { path_for_link: "/w/read.md" }), call("Edit", { path_for_link: "/w/failed.md", result: { preview: "", is_error: true, raw: "" } })]),
    ];
    expect(names({ turns, recent: recent([file("a.md"), file("read.md", BEGAN - 100), file("failed.md", BEGAN - 100)]) }).sort()).toEqual(["a.md", "deep.svg"]);
  });

  it("a file from before the turn is not, whatever names it", () => {
    const turns = [turn([write("/w/a.md"), says("look at a.md, b.png and c.png")])];
    // The second in which the turn began says nothing: the file can be from before it.
    const entries = [file("a.md", BEGAN - 1), file("b.png", BEGAN - 1), file("c.png", BEGAN)];
    expect(names({ turns, recent: recent(entries) })).toEqual([]);
  });

  it("nor one that changed after the turn ended", () => {
    expect(names({ turns: [turn([says("see late.png")])], recent: recent([file("late.png", ENDED + 60)]) })).toEqual([]);
  });

  it("a file a command made is when the turn names it; one that nobody named can be another agent's", () => {
    const shell = call("Bash", { view: { view: "shell", command: "make-shot --out one.png", exit: 0, interrupted: false, background: false } });
    const printed = call("Bash", { result: { preview: "", is_error: false, raw: "wrote out/report.html\n" } });
    const entries = [file("one.png"), file("out/report.html"), file("other.png"), file("data.md"), file("shots/x.png")];
    // "a.md" is no mention of data.md.
    expect(names({ turns: [turn([shell, printed, says("done, see a.md")])], recent: recent(entries) })).toEqual(["report.html", "one.png"]);
    // A folder that is named names its pictures.
    expect(names({ turns: [turn([says("The screenshots are in `shots/`.")])], recent: recent(entries) })).toEqual(["x.png"]);
  });

  it("the message the agent sent to another session names its files; one it got does not", () => {
    const message = (sent: boolean, text: string): Item => ({ item: "PeerMessage", sent, name: "Garden path", text, at: null, msg_id: null });
    const turns = [turn([message(true, "the picture is one.png"), message(false, "mine is two.png")])];
    expect(names({ turns, recent: recent([file("one.png"), file("two.png")]) })).toEqual(["one.png"]);
  });

  it("without any time in the turn only what the agent wrote itself is", () => {
    const turns = [turn([write("/w/a.md"), says("b.png")], null)];
    expect(names({ turns, recent: recent([file("a.md"), file("b.png")]), docs: [doc("d", BEGAN + 1)] })).toEqual(["a.md"]);
  });

  it("a file that was written and is gone again is left out, but only when the listing had to have it", () => {
    const turns = [turn([write("/w/tmp.html")])];
    expect(names({ turns, recent: recent([]) })).toEqual([]);
    expect(names({ turns, recent: recent([], { truncated: true }) })).toEqual(["tmp.html"]);
    expect(names({ turns, recent: recent([], { since_unix: BEGAN + 1 }) })).toEqual(["tmp.html"]);
  });

  it("a runner that cannot list leaves what the agent wrote itself", () => {
    const got = see({ turns: [turn([write("/w/pic.png"), says("other.png")])], recent: null });
    expect(got).toMatchObject([{ name: "pic.png", bytes: null }]);
  });

  it("a document in kb of an earlier turn is not; one the agent wrote is, once, as the document", () => {
    const docs = [doc("old", BEGAN - 10), doc("new", BEGAN + 10), doc("mine", BEGAN + 20, { path: "/w/kb/mine.html" })];
    const got = see({ turns: [turn([write("/w/kb/mine.html")])], recent: recent([file("kb/mine.html")]), docs });
    expect(got).toMatchObject([
      { kind: "kb", name: "Title mine", href: "/a/notes/mine.html" },
      { kind: "kb", name: "Title new" },
    ]);
  });
});

describe("pictures of the conversation", () => {
  it("are those a tool made, and after them those that were read from a file; whose picture it is where both ran, nobody knows", () => {
    const turns = [turn([call("Browser"), image(1), call("Read"), image(2), says("so"), call("Browser"), call("Read"), image(3), image(4), says("and"), image(1), call("Eval"), image(5)])];
    expect(see({ turns }).map((e) => `${e.kind} ${e.key.slice(-1)}`)).toEqual(["shown 1", "shown 5", "looked 4", "looked 3", "looked 2"]);
    expect(names({ turns })).toEqual([1, 2, 3, 4, 5].map((n) => `Picture ${n} from the conversation`));
  });

  it("a result that names its picture says whose it is, also among calls that ran side by side", () => {
    const gave = (n: number) => ({ result: { preview: "", is_error: false, raw: `[{"type":"image","source":{"sha256":"${hash(n)}"}}]` } });
    const turns = [turn([call("Read", { path_for_link: "/tmp/a.png", ...gave(1) }), call("Browser", gave(2)), call("Read", { path_for_link: "/tmp/b.png", ...gave(3) }), image(1), image(2), image(3)])];
    expect(see({ turns })).toMatchObject([{ kind: "shown", sha: hash(2) }, { name: "b.png", sha: hash(3) }, { name: "a.png", sha: hash(1) }]);
  });

  it("without a hash, or where nothing can be read by it, there is nothing to show", () => {
    expect(see({ turns: [turn([call("Browser"), { ...image(1), sha256: null } as Item])] })).toEqual([]);
    expect(see({ turns: [turn([call("Browser"), image(1), ...look("/tmp/a.png", 2)])], stored: false })).toEqual([]);
  });
});

describe("a picture the agent looked at", () => {
  it("stands alone or after all that was made, and says what was read", () => {
    const turns = [turn([...look("/tmp/shot.png", 1)])];
    expect(see({ turns, recent: null })).toMatchObject([{ kind: "looked", name: "shot.png", path: "/tmp/shot.png", sha: hash(1) }]);
    expect(names({ turns: [turn([...look("/tmp/shot.png", 1), write("/w/a.md")])], recent: recent([file("a.md")]) })).toEqual(["a.md", "shot.png"]);
  });

  it("stands once, at its newest place; of a path only the last version", () => {
    const again = [turn([...look("/tmp/a.png", 1), ...look("/tmp/b.png", 2)]), turn([...look("/tmp/copy-of-a.png", 1)])];
    expect(names({ turns: again })).toEqual(["copy-of-a.png", "b.png"]);
    const versions = [turn([...look("/tmp/a.png", 1), ...look("/tmp/b.png", 2), ...look("/tmp/./a.png", 3), ...look("../tmp/a.png", 4)])];
    expect(see({ turns: versions })).toMatchObject([{ sha: hash(4) }, { sha: hash(2) }]);
    // The last version is a picture that stands for another path: the older one does not come back for it.
    const gone = [turn([...look("/tmp/a.png", 1), ...look("/tmp/a.png", 2), ...look("/tmp/b.png", 2)])];
    expect(names({ turns: gone })).toEqual(["b.png"]);
  });

  it("is the file the agent made when it is that, by its path or by its bytes", () => {
    // Nothing else names it: the look does.
    const turns = [turn([...look("/w/out/a.png", 1), ...look("/tmp/copy.png", 1), call("Browser"), image(2), ...look("/tmp/saved.png", 2)])];
    expect(see({ turns, recent: recent([file("out/a.png")]) })).toMatchObject([{ kind: "picture", path: "out/a.png" }, { kind: "shown", sha: hash(2) }]);
  });

  it("from before the turn stays looked at, also in the terminal's folder", () => {
    expect(see({ turns: [turn([...look("/w/old.png", 1)])], recent: recent([file("old.png", BEGAN - 60)]) })).toMatchObject([{ kind: "looked", name: "old.png" }]);
  });

  it("two of one name are told apart by their folder", () => {
    expect(names({ turns: [turn([...look("/tmp/before/s.png", 1), ...look("/tmp/after/s.png", 2)])] })).toEqual(["after/s.png", "before/s.png"]);
  });
});

describe("the list", () => {
  it("documents in kb, pages, pictures, documents; each the newest first; nothing of another kind", () => {
    const entries = [file("a.md", BEGAN + 9), file("b.pdf", BEGAN + 10), file("c.png", BEGAN + 1), file("d.JPG", BEGAN + 2), file("e.html"), file("f.rs"), file("g"), file(".png"), file("h.constructor")];
    const turns = [turn(entries.map((e) => write(`/w/${e.path}`)))];
    expect(names({ turns, recent: recent(entries), docs: [doc("k", BEGAN + 1)] })).toEqual(["Title k", "e.html", "d.JPG", "c.png", "b.pdf", "a.md"]);
  });

  it("tells files of one name apart by their folder, and has an end", () => {
    const two = [file("x/index.html"), file("y/index.html")];
    expect(names({ turns: [turn([says("index.html")])], recent: recent(two) }).sort()).toEqual(["x/index.html", "y/index.html"]);
    const many = Array.from({ length: SEE_MAX + 20 }, (_, i) => file(`p${i}.png`));
    expect(see({ turns: [turn(many.map((e) => write(e.path)))], recent: recent(many) })).toHaveLength(SEE_MAX);
  });
});

describe("a path the agent wrote", () => {
  it("is one below the terminal's folder or none", () => {
    expect(pathIn("/w", "/w/a/b.md")).toBe("a/b.md");
    expect(pathIn("/w/", "./a//b.md")).toBe("a/b.md");
    for (const p of ["/w2/a.md", "/w", "/w/../etc/a.md", "../a.md", "~/a.md", "local://a.md", "/tmp/a.md", ""]) expect(pathIn("/w", p), p).toBeNull();
    // A terminal whose holder does not answer has no folder.
    expect(pathIn("", "/a.md")).toBeNull();
  });
});
