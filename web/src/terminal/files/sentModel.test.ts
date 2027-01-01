import { describe, expect, it } from "vitest";
import type { FileUploadAnswer } from "../../api/generated/FileUploadAnswer";
import type { KeptFile } from "../../api/generated/KeptFile";
import { batchOf, batchSpan, sentRows, type SentSources } from "./sentModel";
import * as Q from "./uploadQueue";

const A = "a".repeat(12);
const B = "b".repeat(12);
const file = (name: string): File => new File(["abc"], name);
const answer = (stored: string, kb: object = { status: "stored", reason: null }): FileUploadAnswer => ({ path: `/up/${stored}`, name: stored, bytes: 3, kind: "text", sha256: "s", mime: null, kb }) as FileUploadAnswer;
const ent = (name: string, at: number) => ({ name, kind: "file" as const, bytes: 3, mtime_unix: at, hidden: false });
const kept = (id: string, sha: string): KeptFile => ({ id, name: `${id}.txt`, size: 3, kept_at: 5, term_id: "t1", mime: null, sha256: sha.padEnd(64, "0"), stub_rel: "", indexed: false });
const rows = (o: Partial<SentSources>) => sentRows({ queue: [], folder: [], kept: [], ...o });
const said = (o: Partial<SentSources>) => rows(o).map((r) => `${r.name} ${r.state}`);

describe("one row for each file", () => {
  it("a row keeps its key from the queue to the listing, and stands once", () => {
    let q = Q.enqueue(Q.emptyQueue, [file("a.txt")], true);
    const key = rows({ queue: q.items })[0].key;
    expect(said({ queue: q.items })).toEqual(["a.txt waiting"]);
    q = Q.progress(Q.start(q, 1), 1, 1, 4);
    expect(rows({ queue: q.items })[0]).toMatchObject({ key, state: "sending", pct: 25 });
    q = Q.succeed(q, 1, answer(`${A}-a.txt`));
    const after = rows({ queue: q.items, folder: [ent(`${A}-a.txt`, 9)] });
    expect(after).toMatchObject([{ key, name: "a.txt", state: "sent", at: 9, stored: `${A}-a.txt` }]);
  });

  it("the newest is on top, also while it is sent; the listing is below, the newest first", () => {
    const q = Q.enqueue(Q.emptyQueue, [file("1"), file("2")], true);
    expect(said({ queue: q.items, folder: [ent(`${A}-old`, 1), ent(`${B}-new`, 2)] })).toEqual(["2 waiting", "1 waiting", "new sent", "old sent"]);
  });

  it("the same bytes sent twice, under two names, are one row: the newest", () => {
    let q = Q.enqueue(Q.emptyQueue, [file("one.txt"), file("two.txt")], true);
    q = Q.succeed(Q.start(q, 1), 1, answer(`${A}-one.txt`));
    q = Q.succeed(Q.start(q, 2), 2, answer(`${A}-two.txt`));
    expect(said({ queue: q.items, folder: [ent(`${A}-one.txt`, 1), ent(`${A}-two.txt`, 2)] })).toEqual(["two.txt sent"]);
  });

  it("says what went wrong, what was too late to cancel, and why kb has no copy", () => {
    let q = Q.enqueue(Q.emptyQueue, [file("bad"), file("late"), file("alone")], true);
    q = Q.fail(Q.start(q, 1), 1, "Upload area is full.");
    q = Q.landed(Q.cancel(Q.start(q, 2), 2), 2, answer(`${A}-late`));
    q = Q.succeed(Q.start(q, 3), 3, answer(`${B}-alone`, { status: "skipped", reason: "quota" }));
    expect(rows({ queue: q.items })).toMatchObject([
      { name: "alone", state: "sent", why: "Only in this terminal: kb has no room for more files" },
      { name: "late", state: "sent", late: true },
      { name: "bad", state: "failed", why: "Upload area is full." },
    ]);
  });

  it("with no folder to read, the files kb kept stand there", () => {
    expect(rows({ folder: null, kept: [kept("k1", A), kept("k2", B)] })).toMatchObject([{ key: "kb:k1", name: "k1.txt", stored: null }, { key: "kb:k2" }]);
  });
});

it("sent once more a file stays in its row, at its place", () => {
  let q = Q.enqueue(Q.emptyQueue, [file("a"), file("b"), file("c")], true);
  for (const id of [1, 2, 3]) q = id === 1 ? Q.fail(Q.start(q, id), id, "no") : Q.succeed(Q.start(q, id), id, answer(`${id}`.repeat(12) + "-x"));
  const before = rows({ queue: q.items }).map((r) => r.key);
  q = Q.retry(q, 1);
  expect(rows({ queue: q.items }).map((r) => r.key)).toEqual(before);
  expect(rows({ queue: q.items })[2]).toMatchObject({ name: "a", state: "waiting", why: null });
  // One that is there is not sent again.
  expect(Q.retry(q, 2)).toEqual(q);
});

it("a terminal that ended while he looks: the row of a file he sent is the one of kb's copy", () => {
  let q = Q.enqueue(Q.emptyQueue, [file("a.txt")], true);
  q = Q.succeed(Q.start(q, 1), 1, answer(`${A}-a.txt`));
  expect(rows({ queue: q.items, folder: null, kept: [kept("k1", A)] })).toMatchObject([{ key: "q:1", state: "sent", kept: { id: "k1" } }]);
});

describe("the line for many", () => {
  const many = Q.enqueue(Q.emptyQueue, [file("1"), file("2"), file("3")], true);
  const end = (s: Q.QueueState, id: number, ok = true) => (ok ? Q.succeed(Q.start(s, id), id, answer(`${A}-${id}`)) : Q.fail(Q.start(s, id), id, "no"));

  it("is not there for one file, and counts for more", () => {
    expect(batchSpan(Q.enqueue(Q.emptyQueue, [file("1")], true).items, null)).toBeNull();
    const span = batchSpan(many.items, null);
    expect(batchOf(end(many, 1).items, span)).toMatchObject({ total: 3, through: 1 });
  });

  it("stays when all are through, speaks of those only, and begins anew with the next many", () => {
    let span = batchSpan(many.items, null);
    const done = end(end(end(many, 1), 2, false), 3);
    span = batchSpan(done.items, span);
    expect(batchOf(done.items, span)).toMatchObject({ total: 3, through: 3, sent: 2, failed: [{ id: 2 }] });
    const one = Q.enqueue(done, [file("4")], true);
    span = batchSpan(one.items, span);
    expect(batchOf(one.items, span)).toMatchObject({ total: 3, through: 3 });
    const more = Q.enqueue(end(one, 4), [file("5"), file("6")], true);
    span = batchSpan(more.items, span);
    expect(batchOf(more.items, span)).toMatchObject({ total: 2, through: 0 });
  });

  it("those that are sent once more are of the same many", () => {
    let span = batchSpan(many.items, null);
    let q = end(end(end(many, 1), 2, false), 3);
    span = batchSpan(q.items, span);
    q = Q.retry(q, 2);
    span = batchSpan(q.items, span);
    expect(batchOf(q.items, span)).toMatchObject({ total: 3, through: 2 });
    // The same answer for the same state: the tab keeps it, and would go round for ever.
    expect(batchSpan(q.items, span)).toBe(span);
    q = end(q, 2);
    span = batchSpan(q.items, span);
    expect(batchOf(q.items, span)).toMatchObject({ total: 3, through: 3, sent: 3, failed: [] });
  });
});
