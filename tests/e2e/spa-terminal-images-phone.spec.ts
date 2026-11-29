import { test, expect, type Page } from "@playwright/test";
import { deflateSync } from "node:zlib";
import { BASE } from "./helpers";

// PALE2E - the Images strip and its picture lightbox at a Pixel-class phone
// width, with the terminal tier admitted. The media route is stubbed with a
// synthetic grey PNG larger than the viewport (so "fits the screen" is a real
// constraint, not a tiny-image accident); the transcript is seeded the way
// spa-images-strip.spec.ts does. The shas are invented 64-hex strings.

test.use({
  viewport: { width: 412, height: 915 },
  deviceScaleFactor: 2.625,
  hasTouch: true,
  isMobile: true,
});

const IMG_W = 1600;
const IMG_H = 2400;

const crcTable = (() => {
  const t: number[] = [];
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t.push(c >>> 0);
  }
  return t;
})();

function crc32(buf: Buffer): number {
  let c = 0xffffffff;
  for (const b of buf) c = crcTable[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type: string, data: Buffer): Buffer {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(data.length, 0);
  head.write(type, 4, "ascii");
  const tail = Buffer.alloc(4);
  tail.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])), 0);
  return Buffer.concat([head, data, tail]);
}

/** A mid-grey 8-bit greyscale PNG of IMG_W x IMG_H. */
function greyPng(): Buffer {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(IMG_W, 0);
  ihdr.writeUInt32BE(IMG_H, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 0; // greyscale
  const row = Buffer.concat([Buffer.from([0]), Buffer.alloc(IMG_W, 0x80)]);
  const raw = Buffer.concat(Array.from({ length: IMG_H }, () => row));
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(raw)),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

async function admit(page: Page): Promise<void> {
  await page.route("**/api/identity", async (route) => {
    const res = await route.fetch();
    const j = (await res.json()) as Record<string, unknown>;
    await route.fulfill({ response: res, json: { ...j, terminal_admitted: true } });
  });
}

async function seed(page: Page, sid: string, sha: string, uuid: string): Promise<void> {
  const lines = [
    JSON.stringify({
      type: "user",
      uuid,
      timestamp: "2026-07-01T09:00:00Z",
      cwd: "/proj/palimg",
      gitBranch: "main",
      promptSource: "typed",
      message: {
        role: "user",
        content: [
          { type: "text", text: "look at this picture" },
          { type: "image", source: { type: "blob_ref", media_type: "image/png", sha256: sha } },
        ],
      },
    }),
    JSON.stringify({
      type: "assistant",
      timestamp: "2026-07-01T09:05:00Z",
      message: { role: "assistant", content: [{ type: "text", text: "Seen it." }] },
    }),
  ];
  const res = await page.request.post(`${BASE}/api/kb/mem/artifacts`, {
    data: {
      title: `Session transcript palimg ${sid}`,
      body_html: `<pre>${lines.join("\n")}</pre>`,
      category: "memory-session",
      session_id: sid,
    },
  });
  expect(res.ok()).toBeTruthy();
  const deadline = Date.now() + 25_000;
  while (Date.now() < deadline) {
    const r = await page.request.get(`${BASE}/api/sessions/${sid}/view?fields=turns&turns=all`);
    if (r.ok() && (await r.text()).includes('"item":"Image"')) return;
    await new Promise((rs) => setTimeout(rs, 250));
  }
  throw new Error("the seeded session never produced an Image item");
}

async function openStrip(page: Page, sid: string): Promise<void> {
  await page.goto(`${BASE}/sessions/${sid}`);
  const section = page.locator('[data-testid="session-sec-images"]');
  await expect(section).toBeVisible();
  // Collapsed on a phone until its summary is tapped.
  await section.locator("summary").click();
}

const VW = 412;
const VH = 915;

test.describe("PALE2E phone images strip and lightbox", () => {
  test("a stored picture shows as one tile, opens in the lightbox, and three gestures dismiss it", async ({ page }) => {
    const sid = "spec-palimg-0001";
    const sha = "cd".repeat(32);
    await seed(page, sid, sha, "1a2b3c4d-5e6f-4a7b-8c9d-0123456789ab");
    const png = greyPng();
    const media: { intent: string | undefined; auth: string | undefined }[] = [];
    await page.route(`**/api/terms/media/${sha}`, async (route) => {
      const h = route.request().headers();
      media.push({ intent: h["x-kb-intent"], auth: h["authorization"] });
      await route.fulfill({ status: 200, contentType: "image/png", body: png });
    });
    await admit(page);
    await openStrip(page, sid);

    const tile = page.locator('[data-testid="kb-imgs-open"]');
    await expect(tile).toHaveCount(1);
    await expect(tile.locator("img")).toBeVisible();
    const box = (await tile.boundingBox())!;
    expect(box.x).toBeGreaterThanOrEqual(0);
    expect(box.x + box.width).toBeLessThanOrEqual(VW + 0.5);
    expect(media.length).toBeGreaterThanOrEqual(1);
    expect(media[0].intent).toBe("terminal");
    expect(media[0].auth).toBeUndefined();

    await tile.scrollIntoViewIfNeeded();
    const inView = await tile.evaluate((el) => {
      const r = el.getBoundingClientRect();
      return r.top >= 0 && r.bottom <= window.innerHeight && r.left >= 0 && r.right <= window.innerWidth;
    });
    expect(inView).toBe(true);

    const lightbox = page.locator('[data-testid="kb-term-lightbox"]');
    await expect(lightbox).toHaveCount(0);

    // 1. The Close picture button.
    await tile.tap();
    await expect(lightbox).toBeVisible();
    await expect(lightbox).toHaveAttribute("role", "dialog");
    await expect(page.getByRole("dialog", { name: "Picture" })).toBeVisible();
    const img = lightbox.locator("img");
    await expect(img).toBeVisible();
    await expect.poll(() => img.evaluate((el) => (el as HTMLImageElement).naturalWidth)).toBe(IMG_W);
    const ib = (await img.boundingBox())!;
    expect(ib.x).toBeGreaterThanOrEqual(0);
    expect(ib.y).toBeGreaterThanOrEqual(0);
    expect(ib.x + ib.width).toBeLessThanOrEqual(VW + 0.5);
    expect(ib.y + ib.height).toBeLessThanOrEqual(VH + 0.5);
    await page.getByRole("button", { name: "Close picture" }).tap();
    await expect(lightbox).toHaveCount(0);
    await expect(tile).toBeFocused();

    // 2. Escape.
    await tile.tap();
    await expect(lightbox).toBeVisible();
    await expect(lightbox).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(lightbox).toHaveCount(0);
    await expect(tile).toBeFocused();

    // 3. A tap on the backdrop (the dialog's top-left corner, clear of the picture and the button).
    await tile.tap();
    await expect(lightbox).toBeVisible();
    await page.touchscreen.tap(4, 4);
    await expect(lightbox).toHaveCount(0);
    await expect(tile).toBeFocused();
  });

  test("a picture the media route cannot find stays a caption tile with no lightbox opener", async ({ page }) => {
    const sid = "spec-palimg-0002";
    const sha = "ef".repeat(32);
    await seed(page, sid, sha, "2b3c4d5e-6f7a-4b8c-9d0e-123456789abc");
    await page.route(`**/api/terms/media/${sha}`, (route) =>
      route.fulfill({ status: 404, contentType: "application/problem+json", body: "{}" }),
    );
    await admit(page);
    await openStrip(page, sid);

    const tiles = page.locator('[data-testid="kb-imgs-tile"]');
    await expect(tiles).toHaveCount(1);
    await expect(tiles.first().locator('[data-testid="kb-imgs-caption"]')).toHaveText("image not stored by kb");
    await expect(page.locator('[data-testid="kb-imgs-open"]')).toHaveCount(0);
    await expect(page.locator('[data-testid="kb-term-lightbox"]')).toHaveCount(0);
  });
});
