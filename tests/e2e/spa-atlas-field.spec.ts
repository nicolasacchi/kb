import { test, expect } from "@playwright/test";
import { BASE, PORT } from "./helpers";

// W3.F-c — the DUAL-FIELD atlas (the operator's own map, onion-skinned
// over the machine's) and the loci walk.
//
// The e2e fixture runs WITHOUT an embedder (see global-setup.ts), so the
// canon corpus draws through the hash placement — which is exactly what
// this spec needs: a dot per artifact, no vectors required. WHERE the first
// dot sits is not fixed, though: `/atlas/points` lists the most recently
// indexed artifact first, specs that run earlier capture time-stamped
// artifacts into canon, and a hash-placed dot can land anywhere in the map.
// Nothing below may assume a position for it.
// The daemon half (`GET/PUT /api/kb/{kb}/atlas/field` +
// `/field/disagreement`) is live regardless; the sidecar lands in the
// temp corpus dir, so a placement written here never touches a real kb.
//
// These specs are SERIAL: the field is ONE per-kb sidecar and the place
// test writes it, so running them in parallel would race over the same
// file.
test.describe.configure({ mode: "serial" });

test.describe("atlas — the operator field", () => {
  test("the field route answers with an empty JSON Canvas doc", async ({
    request,
  }) => {
    const r = await request.get(`${BASE}/api/kb/canon/atlas/field`);
    expect(r.ok()).toBeTruthy();
    const body = await r.json();
    expect(Array.isArray(body.nodes)).toBeTruthy();

    const d = await request.get(
      `${BASE}/api/kb/canon/atlas/field/disagreement`,
    );
    expect(d.ok()).toBeTruthy();
    const dis = await d.json();
    expect(Array.isArray(dis.disagreements)).toBeTruthy();
    // Nothing joined yet is a NUMBER, not a 404 — the honest empty state.
    expect(typeof dis.matched).toBe("number");
  });

  test("the overlay is off by default and opens to an honest empty state", async ({
    page,
  }) => {
    await page.goto(`http://127.0.0.1:${PORT}/?view=atlas`);
    const canvas = page.locator(".atlas__canvas");
    await expect(canvas).toBeVisible();
    // Default OFF: no ghosts, no heat, no place mode.
    await expect(canvas).toHaveAttribute("data-atlas-field-ghosts", "0");
    await expect(canvas).toHaveAttribute("data-atlas-field-heat", "0");
    await expect(page.locator(".atlas-field")).toHaveCount(0);

    await page.locator('[data-kb-act="atlas-field"]').click();
    const bar = page.locator(".atlas-field");
    await expect(bar).toBeVisible();
    // A kb nobody has hand-placed says so, rather than drawing nothing in
    // silence.
    await expect(
      page.getByTestId("atlas-field-empty").or(bar.locator(".atlas-field__note")),
    ).toBeVisible();

    // Heat is a sub-mode of the overlay and flips the canvas hook.
    await page.locator('[data-kb-act="atlas-field-heat"]').click();
    await expect(canvas).toHaveAttribute("data-atlas-field-heat", "1");
  });

  test("place mode drags a ghost, writes the sidecar, and never moves the machine layout", async ({
    page,
    request,
  }) => {
    await page.goto(`http://127.0.0.1:${PORT}/?view=atlas`);
    const canvas = page.locator(".atlas__canvas");
    await expect(canvas).toBeVisible();
    const before = await canvas.getAttribute("data-first-dot");
    expect(before).toBeTruthy();

    await page.locator('[data-kb-act="atlas-field"]').click();
    await page.locator('[data-kb-act="atlas-field-place"]').click();
    await expect(canvas).toHaveAttribute("data-atlas-field-place", "1");
    // While the field query is pending the bar shows a one-line "loading"
    // note; it becomes a multi-line paragraph (or a count line whose text grows
    // once the disagreement query answers) and shifts the canvas. Wait for a
    // settled, non-error note, then for the canvas box to hold still across
    // animation frames. (Not the empty paragraph specifically: a retry sees
    // the earlier attempt's placement, and the cleanup PUT below is never
    // reached on a failed attempt.)
    await expect(page.locator(".atlas-field__note", { hasText: "loading" })).toHaveCount(0);
    await expect(
      page
        .getByTestId("atlas-field-empty")
        .or(page.locator(".atlas-field__note:not(.atlas-field__note--err)")),
    ).toBeVisible();
    await expect
      .poll(async () =>
        canvas.evaluate(
          (el) =>
            new Promise<boolean>((resolve) => {
              const key = () => {
                const r = el.getBoundingClientRect();
                return `${r.x},${r.y},${r.width},${r.height}`;
              };
              const a = key();
              requestAnimationFrame(() =>
                requestAnimationFrame(() => requestAnimationFrame(() => resolve(key() === a))),
              );
            }),
        ),
      )
      .toBe(true);

    // Logical (600×360) → CSS pixels through the same uniform "contain" fit
    // the product hit-tests with (lib/atlasFit.ts), at the default zoom 1 /
    // pan 0. `page.mouse` coordinates are VIEWPORT-relative and the first dot
    // can be anywhere in the map, so every poll:
    //   * scrolls the DOT (not the canvas box) toward the middle of the
    //     viewport, through whichever ancestors actually scroll — the
    //     gallery's `.view` is the scroller here, the window never moves;
    //   * aims the drag at the canvas centre, so the drop lands on the canvas
    //     for a dot in any corner (the canvas can end exactly at the bottom of
    //     the scroll range, where a fixed down-right offset leaves the page);
    //   * waits for the one observable proof that hit-testing is live on the
    //     dot: place mode shows a `move` cursor only once `findHit` answers
    //     for the pointer position, and a press on a miss returns silently
    //     (no drag, no ghost, no error).
    // The field bar's count line can still grow after the settle above (the
    // disagreement query answers late), so the dot and the box are re-read on
    // every poll. `aim` answers "ready" or names the one condition that is not
    // met, so a timeout reports its own cause.
    const putRequests: string[] = [];
    page.on("request", (rq) => {
      if (rq.method() === "PUT" && rq.url().includes("/atlas/field")) putRequests.push(rq.url());
    });
    let from = { x: 0, y: 0 };
    let to = { x: 0, y: 0 };
    let lastState: Record<string, unknown> = {};
    const aim = async (): Promise<string> => {
      const dot = await canvas.getAttribute("data-first-dot");
      if (!dot) return "the canvas exposes no first dot";
      const at = await canvas.evaluate(
        (el, [lx, ly]) => {
          const round = (n: number) => Math.round(n * 10) / 10;
          const name = (e: Element | null) =>
            e ? `<${e.tagName.toLowerCase()} class="${e.getAttribute("class") ?? ""}">` : "nothing";
          const locate = () => {
            const r = el.getBoundingClientRect();
            const scale = Math.min(r.width / 600, r.height / 360);
            return {
              r,
              x: r.left + (r.width - 600 * scale) / 2 + lx * scale,
              y: r.top + (r.height - 360 * scale) / 2 + ly * scale,
            };
          };
          // Innermost scroller first; each takes what its range allows and the
          // next one out gets the rest. Only boxes a reader could scroll.
          let dy = Math.round(locate().y - window.innerHeight / 2);
          for (let n = el.parentElement; n && dy !== 0; n = n.parentElement) {
            if (n !== document.scrollingElement && !/auto|scroll/.test(getComputedStyle(n).overflowY)) continue;
            const top = n.scrollTop;
            n.scrollTop = top + dy;
            dy -= Math.round(n.scrollTop - top);
          }
          const { r, x, y } = locate();
          const start = { x: round(x), y: round(y) };
          const end = {
            x: round(x + (x < r.left + r.width / 2 ? 90 : -90)),
            y: round(y + (y < r.top + r.height / 2 ? 50 : -50)),
          };
          const inView = (p: { x: number; y: number }) =>
            p.x >= 0 && p.y >= 0 && p.x < window.innerWidth && p.y < window.innerHeight;
          const topAt = (p: { x: number; y: number }) => document.elementFromPoint(p.x, p.y);
          return {
            from: start,
            to: end,
            box: { x: round(r.left), y: round(r.top), width: round(r.width), height: round(r.height) },
            viewport: { width: window.innerWidth, height: window.innerHeight },
            zoom: el.getAttribute("data-atlas-zoom"),
            pan: el.getAttribute("data-atlas-pan"),
            fromInView: inView(start),
            toInView: inView(end),
            fromOnCanvas: topAt(start) === el,
            toOnCanvas: topAt(end) === el,
            fromTop: name(topAt(start)),
            toTop: name(topAt(end)),
          };
        },
        dot.split(",").map(Number),
      );
      from = at.from;
      to = at.to;
      lastState = { dot, before, ...at };
      const where =
        `first dot ${dot} at (${from.x}, ${from.y}), drop at (${to.x}, ${to.y}), ` +
        `canvas box ${JSON.stringify(at.box)}, viewport ${at.viewport.width}x${at.viewport.height}, ` +
        `zoom ${at.zoom}, pan ${at.pan}`;
      if (!at.fromInView) return `the dot cannot be scrolled into the viewport: ${where}`;
      if (!at.fromOnCanvas) return `the dot is under ${at.fromTop}, not the canvas: ${where}`;
      if (!at.toInView) return `the drop point is outside the viewport: ${where}`;
      if (!at.toOnCanvas) return `the drop point is under ${at.toTop}, not the canvas: ${where}`;
      await page.mouse.move(from.x, from.y);
      const hovered = await canvas.evaluate(
        (el, p) => {
          const top = document.elementFromPoint(p.x, p.y);
          return {
            cursor: getComputedStyle(el).cursor,
            hoveredOnCanvas: top === el,
            hoveredTop: top ? `<${top.tagName.toLowerCase()} class="${top.getAttribute("class") ?? ""}">` : "nothing",
          };
        },
        from,
      );
      lastState = { ...lastState, ...hovered };
      if (!hovered.hoveredOnCanvas) {
        return `once hovered, the dot is under ${hovered.hoveredTop}, not the canvas: ${where}`;
      }
      if (hovered.cursor !== "move") {
        return `hit-testing finds no dot under the pointer (canvas cursor "${hovered.cursor}"): ${where}`;
      }
      return "ready";
    };
    try {
      await expect
        .poll(aim, { message: "the first dot is on screen, uncovered, and hit-testing answers for it" })
        .toBe("ready");
      await page.mouse.down();
      // A press that missed the dot is silent, so the drag is only worth
      // making once the canvas says it is carrying one.
      await expect
        .poll(() => canvas.evaluate((el) => getComputedStyle(el).cursor), {
          message: "the press picked the dot up",
        })
        .toBe("grabbing");
      const putSeen = page.waitForRequest(
        (rq) => rq.method() === "PUT" && rq.url().includes("/atlas/field"),
        { timeout: 15_000 },
      );
      await page.mouse.move(to.x, to.y, { steps: 10 });
      await page.mouse.up();
      await putSeen;
    } catch (e) {
      await test.info().attach("atlas-place-state.json", {
        contentType: "application/json",
        body: JSON.stringify(
          {
            ...lastState,
            ghosts: await canvas.getAttribute("data-atlas-field-ghosts"),
            bar: await page.locator(".atlas-field").innerText().catch(() => null),
            putRequests,
          },
          null,
          2,
        ),
      });
      throw e;
    }

    // One ghost is drawn for the placement...
    await expect
      .poll(async () =>
        Number(await canvas.getAttribute("data-atlas-field-ghosts")),
      )
      .toBeGreaterThanOrEqual(1);
    // ...the MACHINE coordinate is untouched (read-only, by design)...
    await expect(canvas).toHaveAttribute("data-first-dot", before!);

    // ...and the debounced PUT lands a `file` node in the sidecar.
    await expect
      .poll(
        async () => {
          const r = await request.get(`${BASE}/api/kb/canon/atlas/field`);
          if (!r.ok()) return 0;
          const doc = await r.json();
          return (doc.nodes ?? []).filter(
            (n: { type?: string }) => n.type === "file",
          ).length;
        },
        { timeout: 10_000 },
      )
      .toBeGreaterThanOrEqual(1);

    // Clean up so a re-run starts from the same empty field.
    const put = await request.put(`${BASE}/api/kb/canon/atlas/field`, {
      data: { nodes: [], edges: [] },
    });
    expect(put.ok()).toBeTruthy();
  });

  test("a drop in the same task as the last move still commits (no stale-closure race)", async ({
    page,
    request,
  }) => {
    await page.goto(`http://127.0.0.1:${PORT}/?view=atlas`);
    const canvas = page.locator(".atlas__canvas");
    await expect(canvas).toBeVisible();
    const before = await canvas.getAttribute("data-first-dot");
    expect(before).toBeTruthy();
    await page.locator('[data-kb-act="atlas-field"]').click();
    await page.locator('[data-kb-act="atlas-field-place"]').click();
    await expect(canvas).toHaveAttribute("data-atlas-field-place", "1");
    await canvas.scrollIntoViewIfNeeded();

    // mousedown / mousemove / mouseup dispatched back-to-back in ONE task:
    // React has no chance to re-render between the move and the drop, which
    // is exactly the ordering a loaded CI box produces with real input.
    // The drop must use the latest pointer position, not the last render's.
    const [lx, ly] = before!.split(",").map(Number);
    await canvas.evaluate(
      (el, [px, py]) => {
        const r = el.getBoundingClientRect();
        const x = r.left + (r.width * px) / 600;
        const y = r.top + (r.height * py) / 360;
        const fire = (type: string, cx: number, cy: number) =>
          el.dispatchEvent(
            new MouseEvent(type, {
              bubbles: true,
              cancelable: true,
              clientX: cx,
              clientY: cy,
              button: 0,
              buttons: type === "mouseup" ? 0 : 1,
            }),
          );
        fire("mousedown", x, y);
        fire("mousemove", x + 90, y + 50);
        fire("mouseup", x + 90, y + 50);
      },
      [lx, ly],
    );

    await expect
      .poll(async () =>
        Number(await canvas.getAttribute("data-atlas-field-ghosts")),
      )
      .toBeGreaterThanOrEqual(1);
    await expect(canvas).toHaveAttribute("data-first-dot", before!);
    await expect
      .poll(
        async () => {
          const r = await request.get(`${BASE}/api/kb/canon/atlas/field`);
          if (!r.ok()) return 0;
          const doc = await r.json();
          return (doc.nodes ?? []).filter(
            (n: { type?: string }) => n.type === "file",
          ).length;
        },
        { timeout: 10_000 },
      )
      .toBeGreaterThanOrEqual(1);
    const put = await request.put(`${BASE}/api/kb/canon/atlas/field`, {
      data: { nodes: [], edges: [] },
    });
    expect(put.ok()).toBeTruthy();
  });

  test("the loci walk offers a list and records nothing", async ({ page }) => {
    await page.goto(`http://127.0.0.1:${PORT}/?view=atlas`);
    await expect(page.locator(".atlas__canvas")).toBeVisible();
    await page.locator('[data-kb-act="atlas-tour"]').click();
    const tour = page.getByTestId("atlas-tour");
    await expect(tour).toBeVisible();
    // The picker is the whole entry point: a walk IS a reading list.
    await expect(tour.locator('[data-kb-act="atlas-tour-list"]')).toBeVisible();
    // No progress/percentage/completion chrome anywhere in the bar.
    await expect(tour).not.toContainText("%");
    await expect(tour).toContainText("reading list");
  });
});
