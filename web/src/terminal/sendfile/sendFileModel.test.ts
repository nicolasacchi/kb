import { describe, expect, it } from "vitest";
import type { QueueItem } from "../files/uploadQueue";
import { FILE_CAP_MESSAGE, FILE_MAX_BYTES } from "../files/filesApi";
import { buildRows, classifyFailure, formatBytes, keepCaption, NETWORK_MESSAGE, summarize } from "./sendFileModel";

const file = (name: string, size = 3): File => new File([new Uint8Array(size)], name);
const item = (f: File, over: Partial<QueueItem>): QueueItem => ({
  id: 1,
  file: f,
  index: false,
  status: "queued",
  loaded: 0,
  total: f.size,
  error: null,
  result: null,
  late: false,
  ...over,
});
const big = (): File => {
  const f = file("big.bin");
  Object.defineProperty(f, "size", { value: FILE_MAX_BYTES + 1 });
  return f;
};

describe("classifyFailure", () => {
  it.each([
    [FILE_CAP_MESSAGE, "too-large"],
    [NETWORK_MESSAGE, "error"],
    ["Upload area is full.", "error"],
    ["Upload area is full. 120 MiB are used.", "error"],
    ["The terminal's runner is not reachable. Try again in a moment.", "error"],
    ["Could not upload the file.", "error"],
    ["503 Service Unavailable", "error"],
    ["That file type is not accepted.", "refused"],
    [null, "error"],
  ])("%s -> %s", (m, status) => expect(classifyFailure(m).status).toBe(status));
});

describe("classifyFailure with an HTTP status", () => {
  it.each([
    [0, "error"],
    [500, "error"],
    [502, "error"],
    [408, "error"],
    [429, "error"],
    [400, "refused"],
    [415, "refused"],
    [409, "refused"],
  ])("status %i -> %s whatever the message", (st, kind) => expect(classifyFailure("some typed detail", st).status).toBe(kind));
  it("the quota line stays retryable on 413 and the cap line stays too-large", () => {
    expect(classifyFailure("Upload area is full. 120 MiB are used.", 413).status).toBe("error");
    expect(classifyFailure(FILE_CAP_MESSAGE, 413).status).toBe("too-large");
  });
  it("buildRows reads the status off the queue item", () => {
    const a = file("a");
    expect(buildRows([a], [item(a, { status: "error", error: "boom", errorStatus: 502 })])[0].status).toBe("error");
    expect(buildRows([a], [item(a, { status: "error", error: "boom", errorStatus: 422 })])[0].status).toBe("refused");
  });
});

describe("buildRows", () => {
  it("is ready, too-large and refused before anything is sent", () => {
    const rows = buildRows([file("a"), big(), file("empty", 0)], []);
    expect(rows.map((r) => r.status)).toEqual(["ready", "too-large", "refused"]);
  });
  it("maps queue statuses by File identity and the newest item wins", () => {
    const a = file("a");
    const b = file("b");
    const c = file("c");
    const rows = buildRows(
      [a, b, c],
      [
        item(a, { id: 1, status: "error", error: NETWORK_MESSAGE }),
        item(a, { id: 2, status: "done", result: { path: "/p/a" } as never }),
        item(b, { id: 3, status: "uploading" }),
        item(c, { id: 4, status: "error", error: "Bad type." }),
      ],
    );
    expect(rows.map((r) => r.status)).toEqual(["done", "uploading", "refused"]);
    expect(rows[0].result?.path).toBe("/p/a");
    expect(rows[2].message).toBe("Bad type.");
  });
  it("a cancelled item is sendable again", () => {
    const a = file("a");
    expect(buildRows([a], [item(a, { status: "cancelled" })])[0].status).toBe("ready");
  });
});

describe("summarize", () => {
  it("flags a partial only when finished with both done and failed", () => {
    const a = file("a");
    const b = file("b");
    const done = item(a, { status: "done", result: {} as never });
    expect(summarize(buildRows([a, b], [done, item(b, { id: 2, status: "error", error: NETWORK_MESSAGE })])).partial).toBe(true);
    expect(summarize(buildRows([a, b], [done, item(b, { id: 2, status: "uploading" })])).partial).toBe(false);
    expect(summarize(buildRows([a, b], [done])).partial).toBe(false);
  });
});

describe("captions", () => {
  it("formats sizes", () => {
    expect(formatBytes(10)).toBe("10 B");
    expect(formatBytes(2048)).toBe("2.0 KiB");
    expect(formatBytes(3 * 1024 * 1024)).toBe("3.0 MiB");
  });
  it("says every keep status", () => {
    const k = { status: "stored", reason: null, id: "i", stub_rel: "s", created: true, inlined: false };
    expect(keepCaption(k)).toBe("Stored in kb");
    expect(keepCaption({ ...k, created: false })).toBe("Already stored in kb");
    expect(keepCaption({ ...k, status: "skipped", reason: "not-configured" })).toBe("Not kept in kb (not-configured)");
    expect(keepCaption({ ...k, status: "failed", reason: "disk" })).toBe("kb keep failed: disk");
  });
});
