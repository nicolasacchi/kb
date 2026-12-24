import { test, expect, type APIRequestContext } from "@playwright/test";
import { unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { BASE } from "./helpers";

// The reading place on the website: a document opens where the person stopped
// and offers the start, one that fits on the screen can become read, and a
// mark by hand can be undone. Own documents, because every other spec leaves
// reading behind in the shared ones. `zz-` keeps a leaked file away from the
// specs that count documents.

const CORPUS = process.env.KB_E2E_CORPUS;

async function withDoc(
  request: APIRequestContext,
  name: string,
  html: string,
  run: (id: string, url: string) => Promise<void>,
) {
  expect(CORPUS, "KB_E2E_CORPUS must be exported by global-setup.ts").toBeTruthy();
  const path = join(CORPUS as string, name);
  writeFileSync(path, html, "utf-8");
  try {
    let id = "";
    await expect
      .poll(
        async () => {
          const r = await request.get(`${BASE}/api/kb/canon/docs/by-path/${name}`);
          if (r.ok()) id = ((await r.json()) as { id: string }).id;
          return id;
        },
        { timeout: 30_000 },
      )
      .not.toBe("");
    await run(id, `${BASE}/a/canon/${name}`);
  } finally {
    unlinkSync(path);
  }
}

const htmlPage = (title: string, body: string) =>
  `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title}</title></head><body><h1>${title}</h1>${body}</body></html>`;

test("a document opens where the reader stopped and offers the start", async ({
  page,
  request,
}) => {
  const names = ["Alpha", "Beta", "Gamma", "Delta"];
  const body = names
    .map((n) => `<h2>${n}</h2>${"<p>Some words to read in this part.</p>".repeat(40)}`)
    .join("");
  await withDoc(request, "reading-place-long.html", htmlPage("Place Long", body), async (id, url) => {
    // An earlier reading, as a beacon: through Alpha and Beta, now in Gamma.
    const open = await request.post(`${BASE}/api/kb/canon/history/open`, {
      data: { artifact_id: id },
    });
    const { visit_id } = (await open.json()) as { visit_id: number };
    const beacon = await request.post(`${BASE}/api/kb/canon/history/reading`, {
      data: {
        visit_id,
        artifact_id: id,
        active_ms: 200_000,
        last_section: "kb-h-gamma",
        sections: names.map((n, idx) => ({
          id: `kb-h-${n.toLowerCase()}`,
          idx,
          text: n,
          level: 2,
          words: 280,
          content_px: 1500,
          dwell_ms: idx < 2 ? 90_000 : 0,
          enters: idx < 3 ? 1 : 0,
        })),
      },
    });
    expect(beacon.status()).toBe(204);

    await page.goto(url);
    const frame = page.frameLocator(".detail__frame");
    const offer = page.getByTestId("resumed");
    await expect(offer).toContainText("Gamma");
    await expect(frame.locator("#kb-h-gamma")).toBeInViewport();

    await offer.getByRole("button", { name: "From the start" }).click();
    await expect(offer).toHaveCount(0);
    await expect(frame.locator("h1")).toBeInViewport();

    // A link to a section is the more specific wish: no jump to the place.
    await page.goto(`${url}?sec=kb-h-alpha`);
    await expect(frame.locator("#kb-h-alpha")).toBeInViewport();
    await expect(offer).toHaveCount(0);
  });
});

test("a document of one screen becomes read, and a mark by hand can be undone", async ({
  page,
  request,
}) => {
  await withDoc(
    request,
    "reading-place-short.html",
    htmlPage("Place Short", "<p>Two short lines, all of them on the screen.</p>"),
    async (_id, url) => {
      await page.goto(url);
      const state = page.locator(".kb-pinsp__readby--mark");
      // Opening it is not reading it.
      await expect(state).toBeVisible();
      await expect(state).not.toContainText("Mark as unread");
      await expect(state).toContainText("Mark as unread", { timeout: 20_000 });

      await state.getByRole("button", { name: "Mark as unread" }).click();
      await expect(state).toContainText("Unread (marked by you)");
      await page.getByRole("button", { name: "Undo" }).click();
      await expect(state).toContainText("Mark as unread");

      // The key does the same.
      await page.locator("body").press("x");
      await expect(state).toContainText("Unread (marked by you)");
      await page.locator("body").press("x");
      await expect(state).toContainText("Read (marked by you)");

      // The library says so too.
      await page.goto(`${BASE}/?kb=canon&folder=`);
      const card = page.locator(".kb-card").filter({
        has: page.getByRole("link", { name: /^Open Place Short/ }),
      });
      await expect(card.locator(".kb-card__progress--done")).toHaveAttribute(
        "aria-label",
        "fully read",
      );
    },
  );
});
