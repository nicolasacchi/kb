// The real decompressor against real deflate data: a whole frame, broken data,
// and data that expands past what the frame declares.

import { afterEach, describe, expect, it, vi } from "vitest";
import { inflater } from "./inflate";

async function deflateRaw(data: Uint8Array): Promise<Uint8Array> {
  const packed = new Blob([data as Uint8Array<ArrayBuffer>]).stream().pipeThrough(new CompressionStream("deflate-raw"));
  return new Uint8Array(await new Response(packed).arrayBuffer());
}

describe("inflater", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("fills exactly the declared room, and rejects anything that does not", async () => {
    const inflate = inflater();
    if (inflate === undefined) throw new Error("this runtime has no deflate-raw");
    // One frame of the tap: 64 KiB.
    const text = new Uint8Array(64 * 1024).map((_, i) => 32 + ((i * i) % 90));
    const body = await deflateRaw(text);
    expect(body.length).toBeLessThan(text.length);
    const room = new Uint8Array(text.length);
    await inflate(body, room);
    expect(room).toEqual(text);

    await expect(inflate(body, new Uint8Array(text.length - 1)), "expands past its length").rejects.toThrow("longer");
    await expect(inflate(body, new Uint8Array(text.length + 1)), "ends early").rejects.toThrow("shorter");
    await expect(inflate(body.subarray(0, body.length / 2), room), "cut").rejects.toThrow();
    await expect(inflate(new Uint8Array(64).fill(0xff), room), "not deflate data").rejects.toThrow();
  });

  it("is absent where the browser lacks the class or the format", () => {
    vi.stubGlobal("DecompressionStream", undefined);
    expect(inflater()).toBeUndefined();
    vi.stubGlobal("DecompressionStream", class {
      constructor(format: string) {
        throw new TypeError(`Unsupported compression format: '${format}'`);
      }
    });
    expect(inflater()).toBeUndefined();
  });
});
