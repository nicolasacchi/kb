// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { ImageDefStore } from "./imageDefs";
import { MediaCache } from "./media";
import { normalizeBg, PlaceholderRenderer, type Metrics } from "./renderer";
import { FakeFrames, FakeTerm } from "./fakeTerm";
import type { ImageDefFrame } from "../wire";

const SHA = "d".repeat(64);
const ID = 0x010203;

function def(over: Partial<ImageDefFrame> = {}): ImageDefFrame {
  return {
    t: "imagedef", seq: 1, id: ID, gen: 1, sha256: SHA, mime: "image/png",
    w: 400, h: 200, cols: 4, rows: 3, offset: 0, ...over,
  };
}

function setup(metrics: Partial<Metrics> = {}, bg = "#000000") {
  const fake = new FakeTerm(20, 10);
  const defs = new ImageDefStore();
  const media = new MediaCache({
    fetchImpl: (() => Promise.resolve(new Response(new Uint8Array(4), { status: 200 }))) as typeof fetch,
    createObjectURL: () => "blob:test/pic",
    revokeObjectURL: () => {},
    decode: () => Promise.resolve(),
    sleep: () => Promise.resolve(),
  });
  let measured = 0;
  const m: Metrics = { cw: 10, ch: 20, dpr: 1, ...metrics };
  const frames = new FakeFrames();
  const renderer = new PlaceholderRenderer(fake.asTerm(), defs, media, {
    bg,
    measure: () => {
      measured += 1;
      return { ...m };
    },
    requestFrame: frames.request,
    cancelFrame: frames.cancel,
  });
  return { fake, defs, media, renderer, measured: () => measured, m, frames };
}

const clips = (fake: FakeTerm): HTMLElement[] =>
  [...fake.screen.querySelectorAll<HTMLElement>(".kbgfx-clip")];
const px = (v: string): number => Number.parseFloat(v);

afterEach(() => {
  document.body.innerHTML = "";
});

describe("PlaceholderRenderer", () => {
  it("takes the terminal's minimum contrast once for a terminal with pictures and returns it on dispose", () => {
    const { fake, renderer } = setup();
    fake.options.minimumContrastRatio = 4.5;
    const before = fake.optionWrites;
    fake.picture(ID, 0, 0, 2, 2);
    renderer.render();
    expect(fake.options.minimumContrastRatio).toBe(1);
    // The pictures go away and come back: the option is not touched again.
    fake.clearAll();
    renderer.render();
    fake.picture(ID, 0, 0, 2, 2);
    renderer.render();
    expect(fake.options.minimumContrastRatio).toBe(1);
    expect(fake.optionWrites - before).toBe(1);
    renderer.dispose();
    expect(fake.options.minimumContrastRatio).toBe(4.5);
    expect(fake.optionWrites - before).toBe(2);
  });

  it("never writes the contrast option while pictures scroll in and out of view", () => {
    const { fake, renderer, frames } = setup();
    fake.options.minimumContrastRatio = 4.5;
    // Pictures 60 lines apart in a 10-row terminal: between two of them no
    // placeholder is on screen, nor anywhere in the scan window.
    for (let i = 0; i < 20; i += 1) fake.picture(i + 1, 5 + i * 60, 2, 4, 3);
    fake.baseY = 1200;
    // The last picture is on screen: the option is taken here, once.
    fake.scrollTo(1140);
    frames.settle();
    expect(fake.options.minimumContrastRatio).toBe(1);
    const before = fake.optionWrites;
    const made = renderer.stats.decosCreated;
    for (let y = 1200; y >= 0; y -= 3) {
      fake.scrollTo(y);
      frames.run();
    }
    for (let y = 0; y <= 1200; y += 3) {
      fake.scrollTo(y);
      frames.run();
    }
    expect(fake.optionWrites - before).toBe(0);
    expect(fake.options.minimumContrastRatio).toBe(1);
    // The scroll did pass the pictures: each one came into the window and left it, twice.
    expect(renderer.stats.decosCreated - made).toBeGreaterThan(100);
  });

  it("returns the contrast after a rebuild that left no picture, and takes it again when one shows", () => {
    const { fake, renderer } = setup();
    fake.options.minimumContrastRatio = 4.5;
    fake.picture(ID, 0, 0, 2, 2);
    renderer.render();
    // Still showing a picture: nothing to return.
    renderer.restoreContrastIfNoPictures();
    expect(fake.options.minimumContrastRatio).toBe(1);
    fake.clearAll();
    renderer.render();
    renderer.restoreContrastIfNoPictures();
    expect(fake.options.minimumContrastRatio).toBe(4.5);
    fake.picture(ID, 0, 0, 2, 2);
    renderer.render();
    expect(fake.options.minimumContrastRatio).toBe(1);
  });

  it("keeps live decorations and markers bounded by the scan window over a long scroll", () => {
    const { fake, renderer, frames } = setup();
    // 200 pictures of 4 rows, 20 lines apart: 800 placeholder runs in 4000 lines.
    for (let i = 0; i < 200; i += 1) fake.picture(i + 1, i * 20, 2, 4, 4);
    fake.baseY = 3990;
    fake.cursorY = 9;
    // The window is a screen above the viewport through a screen below it:
    // 30 lines here, which can hold the rows of at most two pictures.
    const bound = 8;
    let worst = 0;
    for (let y = 3990; y >= 0; y -= 3) {
      fake.scrollTo(y);
      frames.run();
      worst = Math.max(worst, renderer.liveDecorations, fake.liveDecorations, fake.liveMarkers);
    }
    expect(renderer.stats.decosCreated).toBeGreaterThan(700);
    expect(worst).toBeLessThanOrEqual(bound);
    expect(renderer.stats.decosCreated - renderer.stats.decosDisposed).toBe(renderer.liveDecorations);
    expect(fake.liveDecorations).toBe(renderer.liveDecorations);
    expect(fake.liveMarkers).toBe(renderer.liveDecorations);
  });

  it("recolours a row before it scrolls into view", () => {
    const { fake, renderer, frames } = setup();
    // Rows 12..14 are below a 10-row viewport at the top, inside the window.
    fake.picture(ID, 12, 2, 4, 3);
    fake.fire("render");
    frames.run();
    expect(clips(fake)).toHaveLength(0);
    expect(renderer.liveDecorations).toBe(3);
    const made = fake.refreshes;
    fake.scrollTo(5);
    expect(clips(fake)).toHaveLength(1);
    // No decoration was registered for the rows that just became visible.
    expect(fake.refreshes).toBe(made);
  });

  it("lays out at most once per animation frame, whatever asks for it", () => {
    const { fake, renderer, frames, measured } = setup();
    fake.picture(ID, 1, 2, 4, 3);
    fake.fire("render");
    expect(renderer.stats.frames).toBe(1);
    // Same frame: a second render event, a store change and a metric notification.
    fake.fire("render");
    renderer.schedule();
    renderer.notifyMetricsChanged();
    expect(renderer.stats.frames).toBe(1);
    expect(measured()).toBe(1);
    // The next frame owes exactly one pass for all of them.
    frames.run();
    expect(renderer.stats.frames).toBe(2);
    fake.fire("render");
    renderer.schedule();
    expect(renderer.stats.frames).toBe(2);
    frames.run();
    expect(renderer.stats.frames).toBe(3);
    // Nothing further is asked: the chain ends.
    expect(frames.settle()).toBeLessThanOrEqual(1);
    expect(frames.pending).toBe(0);
    expect(renderer.stats.frames).toBe(3);
  });

  it("a render event that arrives before the frame's own callback still gets its pass in that frame", () => {
    const { fake, frames } = setup();
    fake.picture(ID, 1, 2, 4, 3);
    fake.fire("render");
    // Next frame, xterm's callback runs first: the scroll it painted is deferred to
    // the renderer's own callback later in the same frame, not dropped.
    fake.viewportY = 1;
    fake.fire("render");
    expect(clips(fake)[0].style.top).toBe("20px");
    frames.run();
    expect(clips(fake)[0].style.top).toBe("0px");
  });

  it("forces no layout while scrolling or repainting with unchanged metrics", () => {
    const { fake, renderer, frames, measured } = setup();
    for (let i = 0; i < 10; i += 1) fake.picture(i + 1, i * 8, 2, 4, 4);
    fake.baseY = 80;
    fake.scrollTo(70);
    frames.settle();
    // One measurement for the first layout and one verification on the next frame.
    expect(measured()).toBe(2);
    for (let y = 80; y >= 0; y -= 1) {
      fake.scrollTo(y);
      frames.run();
    }
    for (let i = 0; i < 20; i += 1) {
      fake.fire("render");
      frames.run();
    }
    expect(renderer.stats.frames).toBeGreaterThan(100);
    expect(measured()).toBe(2);
  });

  it("measures at most once per frame after a metric change", () => {
    const { fake, renderer, frames, measured, m } = setup();
    fake.picture(ID, 1, 2, 4, 3);
    fake.fire("render");
    frames.settle();
    const before = measured();
    m.cw = 12;
    renderer.notifyMetricsChanged();
    fake.fire("resize");
    frames.run();
    expect(measured() - before).toBe(1);
    expect(clips(fake)[0].style.left).toBe("24px");
    // The verification frame, then silence.
    frames.run();
    expect(measured() - before).toBe(2);
    frames.settle();
    expect(measured() - before).toBe(2);
  });

  it("builds no cell string for a screen of ordinary text", () => {
    const { fake, renderer, frames, measured } = setup();
    for (let y = 0; y < 40; y += 1) fake.text(y, 0, "plain text, an e\u0301 accent");
    // A combining mark that is not in the placeholder table, an emoji, a wide CJK cell.
    fake.lines[3][4] = { ch: "a\u0323" };
    fake.lines[4][4] = { ch: "\u{1F600}" };
    fake.lines[5][4] = { ch: "\u6f22" };
    fake.baseY = 30;
    for (let y = 30; y >= 0; y -= 1) {
      fake.scrollTo(y);
      frames.run();
    }
    expect(fake.charReads).toBe(0);
    expect(measured()).toBe(0);
    expect(frames.pending).toBe(0);
    expect(renderer.stats.frames).toBe(0);
  });

  it("scans one screen a frame while plain output arrives at a view that holds still", () => {
    const { fake, renderer, frames } = setup();
    for (let y = 0; y < 60; y += 1) fake.text(y, 0, "scroll-back and screen");
    fake.baseY = 50;
    fake.scrollTo(50);
    frames.settle();
    const before = fake.cellReads;
    // Twenty frames of output: a line is added, the view follows the bottom.
    for (let i = 0; i < 20; i += 1) {
      fake.text(60 + i, 0, "one more line of output");
      fake.baseY += 1;
      fake.scrollTo(fake.baseY);
      frames.run();
    }
    expect(fake.cellReads - before).toBe(20 * fake.rows * fake.cols);
    // A picture printed into that view is found there, and from then on its neighbourhood is watched.
    fake.picture(ID, 80, 2, 4, 3);
    fake.baseY = 73;
    fake.scrollTo(73);
    expect(clips(fake)).toHaveLength(1);
    expect(renderer.liveDecorations).toBe(3);
    frames.run();
    // It scrolls out above the viewport: still decorated, a screen away.
    for (let i = 0; i < 12; i += 1) {
      fake.text(83 + i, 0, "output after the picture");
      fake.baseY += 1;
      fake.scrollTo(fake.baseY);
      frames.run();
    }
    expect(clips(fake)).toHaveLength(0);
    expect(renderer.liveDecorations).toBe(3);
  });

  it("reads strings only for cells that can be placeholders", () => {
    const { fake, renderer } = setup();
    for (let y = 0; y < 10; y += 1) fake.text(y, 0, "twenty cells of text");
    fake.picture(ID, 2, 3, 4, 2);
    // A bare placeholder (no marks) continues the cell before it.
    fake.lines[2][7] = { ch: String.fromCodePoint(0x10eeee), fg: ID };
    renderer.render();
    expect(fake.charReads).toBe(9);
    expect(clips(fake)).toHaveLength(1);
    expect(px(clips(fake)[0].style.width)).toBe(50);
  });

  it("a decoration that makes xterm render at once does not re-enter the pass", () => {
    const { fake, renderer, frames } = setup();
    fake.renderOnDecoration = true;
    fake.picture(ID, 1, 2, 4, 3);
    fake.fire("render");
    expect(renderer.stats.frames).toBe(1);
    expect(fake.decorations).toHaveLength(3);
    expect(fake.liveMarkers).toBe(3);
    // The render it caused is answered on the next frame, and creates nothing new.
    frames.run();
    expect(renderer.stats.frames).toBe(2);
    expect(fake.decorations).toHaveLength(3);
    expect(renderer.liveDecorations).toBe(3);
  });

  it("moves a picture with its rows in the render event of the scroll, by whole rows", async () => {
    const { fake, renderer, defs, media, frames } = setup();
    defs.apply(def({ cols: 4, rows: 6 }));
    await media.load(SHA);
    fake.picture(ID, 10, 1, 4, 6);
    fake.baseY = 12;
    fake.scrollTo(8);
    frames.settle();
    for (const y of [9, 10, 11, 12, 13, 12, 11, 8]) {
      fake.scrollTo(y);
      const [clip] = clips(fake);
      const img = clip.querySelector<HTMLElement>(".kbgfx-img")!;
      // The picture's first row sits at buffer line 10: its box is (10 - y) rows from the top.
      expect(px(clip.style.top) + px(img.style.top)).toBe((10 - y) * 20);
      expect(px(clip.style.top)).toBe(Math.max(0, 10 - y) * 20);
      frames.run();
    }
    expect(renderer.stats.imgCreated).toBe(1);
  });

  it("clip rect is the snapped visible cell bounds", () => {
    const { fake, renderer } = setup({ cw: 8.25, ch: 17.5, dpr: 2 });
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    const [clip] = clips(fake);
    // columns 2..5 -> 16.5 .. 49.5 css px; rows 1..3 -> 17.5 .. 70, snapped to device px.
    expect(px(clip.style.left)).toBe(16.5);
    expect(px(clip.style.top)).toBe(17.5);
    expect(px(clip.style.width)).toBe(33);
    expect(px(clip.style.height)).toBe(52.5);
    expect(clip.dataset.kbgfxId).toBe(String(ID));
  });

  it("exposes the def version on the clip for the e2e suite", () => {
    const { fake, renderer, defs } = setup();
    defs.apply(def());
    fake.picture(ID, 0, 0, 2, 2);
    renderer.render();
    expect(clips(fake)[0].dataset.kbgfxVer).toBe("1");
    defs.apply(def({ sha256: "f".repeat(64) }));
    renderer.render();
    expect(clips(fake)[0].dataset.kbgfxVer).toBe("2");
  });

  it("picture box uses ImageDef cols x rows", async () => {
    const { fake, renderer, defs, media } = setup();
    defs.apply(def({ cols: 8, rows: 6 }));
    await media.load(SHA);
    // Only 4x3 cells are on screen: the picture box is still 8x6 cells.
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    const img = fake.screen.querySelector<HTMLElement>(".kbgfx-img");
    expect(img).not.toBeNull();
    expect(px(img!.style.left)).toBe(0);
    expect(px(img!.style.top)).toBe(0);
    expect(px(img!.style.width)).toBe(80);
    expect(px(img!.style.height)).toBe(120);
    expect((img as HTMLImageElement).src).toContain("blob:test/pic");
    expect(renderer.stats.imgCreated).toBe(1);
  });

  it("falls back to the visible extent while the def is unknown", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 0, 0, 5, 2);
    renderer.render();
    expect(clips(fake)).toHaveLength(1);
    expect(fake.screen.querySelector(".kbgfx-missing")).not.toBeNull();
  });

  it("top crop when origin row is above the viewport", async () => {
    const { fake, renderer, defs, media } = setup();
    defs.apply(def({ cols: 4, rows: 6 }));
    await media.load(SHA);
    // Picture starts at abs line 0, viewport starts at line 2: rows 2..5 show.
    fake.picture(ID, 0, 1, 4, 6);
    fake.viewportY = 2;
    fake.baseY = 2;
    renderer.render();
    const [clip] = clips(fake);
    expect(px(clip.style.top)).toBe(0);
    expect(px(clip.style.height)).toBe(80);
    const img = clip.querySelector<HTMLElement>(".kbgfx-img")!;
    expect(px(img.style.top)).toBe(-40);
    expect(px(img.style.height)).toBe(120);
    expect(px(img.style.left)).toBe(0);
    expect(px(img.style.width)).toBe(40);
  });

  it("unknown id shows image unavailable then swaps to the picture when the def and bytes arrive", async () => {
    const { fake, renderer, defs, media } = setup();
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    const missing = fake.screen.querySelector<HTMLElement>(".kbgfx-missing");
    expect(missing?.textContent).toBe("image unavailable");
    const clip = clips(fake)[0];
    expect(px(missing!.style.width)).toBe(px(clip.style.width));
    expect(px(missing!.style.height)).toBe(px(clip.style.height));
    // The def arrives, bytes still loading: a neutral box without the error text.
    defs.apply(def());
    renderer.render();
    expect(fake.screen.querySelector(".kbgfx-missing")).toBeNull();
    expect(fake.screen.querySelector(".kbgfx-pending")?.textContent).toBe("");
    // Bytes arrive: the picture replaces the box.
    await media.load(SHA);
    renderer.render();
    expect(fake.screen.querySelector(".kbgfx-pending")).toBeNull();
    expect(fake.screen.querySelectorAll(".kbgfx-img")).toHaveLength(1);
    expect(clips(fake)).toHaveLength(1);
  });

  it("a sticky missing picture shows image unavailable", async () => {
    const { fake, renderer, defs } = setup();
    const media = new MediaCache({
      fetchImpl: (() => Promise.resolve(new Response(null, { status: 404 }))) as typeof fetch,
      sleep: () => Promise.resolve(),
    });
    const r2 = new PlaceholderRenderer(fake.asTerm(), defs, media, {
      bg: "#000000",
      measure: () => ({ cw: 10, ch: 20, dpr: 1 }),
      requestFrame: () => 0,
      cancelFrame: () => {},
    });
    renderer.dispose();
    defs.apply(def());
    await media.load(SHA);
    fake.picture(ID, 0, 0, 2, 2);
    r2.render();
    expect(clips(fake)).toHaveLength(1);
    expect(fake.screen.querySelector(".kbgfx-missing")?.textContent).toBe("image unavailable");
    r2.dispose();
  });

  it("a new def version swaps the img src", async () => {
    const { fake, renderer, defs, media } = setup();
    defs.apply(def());
    await media.load(SHA);
    fake.picture(ID, 0, 0, 4, 3);
    renderer.render();
    const img = fake.screen.querySelector<HTMLImageElement>(".kbgfx-img")!;
    const first = img.src;
    const sha2 = "e".repeat(64);
    defs.apply(def({ sha256: sha2 }));
    // Same element would keep the old picture until bytes for the new sha load.
    renderer.render();
    expect(fake.screen.querySelector(".kbgfx-img")).toBeNull();
    expect(fake.screen.querySelector(".kbgfx-pending")).not.toBeNull();
    await media.load(sha2);
    renderer.render();
    expect(fake.screen.querySelectorAll(".kbgfx-img")).toHaveLength(1);
    expect(first).toContain("blob:");
    expect(defs.get(ID)?.version).toBe(2);
  });

  it("decorations cover exactly the placeholder runs", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 1, 2, 4, 2);
    fake.picture(0x0a0b0c, 1, 10, 3, 1);
    fake.text(2, 0, "hi");
    renderer.render();
    const made = fake.decorations.map((d) => ({
      line: (d.opts.marker as unknown as { line: number }).line,
      x: d.opts.x,
      width: d.opts.width,
      height: d.opts.height,
      fg: d.opts.foregroundColor,
      bg: d.opts.backgroundColor,
      layer: d.opts.layer,
    }));
    const key = (o: { line: number; x: number }): number => o.line * 100 + o.x;
    expect(made.sort((a, b) => key(a) - key(b))).toEqual([
      { line: 1, x: 2, width: 4, height: 1, fg: "#000000", bg: "#000000", layer: "top" },
      { line: 1, x: 10, width: 3, height: 1, fg: "#000000", bg: "#000000", layer: "top" },
      { line: 2, x: 2, width: 4, height: 1, fg: "#000000", bg: "#000000", layer: "top" },
    ]);
    expect(renderer.stats.decosCreated).toBe(3);
    // The counters are mirrored into the DOM for the e2e suite.
    const ov = fake.screen.querySelector<HTMLElement>(".kbgfx-overlay")!;
    expect(ov.dataset.kbgfxDecosCreated).toBe("3");
    expect(ov.dataset.kbgfxDecosDisposed).toBe("0");
    expect(ov.dataset.kbgfxDecosLive).toBe("3");
    // A second render with nothing changed creates nothing new.
    renderer.render();
    expect(renderer.stats.decosCreated).toBe(3);
    expect(renderer.liveDecorations).toBe(3);
  });

  it("decorations are disposed when the run disappears", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 1, 2, 4, 2);
    renderer.render();
    expect(renderer.liveDecorations).toBe(2);
    // Overwrite line 2 with text: its run is gone, line 1's stays.
    fake.lines[2] = [];
    fake.text(2, 0, "plain text");
    renderer.render();
    expect(renderer.liveDecorations).toBe(1);
    expect(renderer.stats.decosDisposed).toBe(1);
    expect(fake.decorations.filter((d) => d.disposed)).toHaveLength(1);
    expect(clips(fake)).toHaveLength(1);
  });

  it("ED3 repaint leaves no decoration leak", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    expect(renderer.liveDecorations).toBe(3);
    // Clear (markers die, xterm disposes their decorations), then the same
    // picture is reprinted.
    fake.clearAll();
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    const s = renderer.stats;
    expect(s.decosCreated - s.decosDisposed).toBe(renderer.liveDecorations);
    expect(renderer.liveDecorations).toBe(3);
    expect(fake.liveDecorations).toBe(3);
    // And a clear with nothing reprinted drains to zero.
    fake.clearAll();
    renderer.render();
    expect(renderer.stats.decosCreated - renderer.stats.decosDisposed).toBe(0);
    expect(renderer.liveDecorations).toBe(0);
    expect(clips(fake)).toHaveLength(0);
  });

  it("setTheme disposes and recreates decorations with the new background", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 1, 2, 4, 2);
    renderer.render();
    const before = fake.decorations.slice();
    expect(before).toHaveLength(2);
    renderer.setTheme("#112233");
    expect(before.every((d) => d.disposed)).toBe(true);
    const after = fake.decorations.filter((d) => !d.disposed);
    expect(after).toHaveLength(2);
    for (const d of after) {
      expect(d.opts.foregroundColor).toBe("#112233");
      expect(d.opts.backgroundColor).toBe("#112233");
    }
    expect(clips(fake)[0].style.background).toMatch(/#112233|rgb\(17, 34, 51\)/);
    const s = renderer.stats;
    expect(s.decosCreated - s.decosDisposed).toBe(renderer.liveDecorations);
  });

  it("setTheme recolours the rows a screen away from the viewport too", () => {
    const { fake, renderer, frames } = setup();
    // One picture on screen, one below the 10-row viewport, inside the window.
    fake.picture(ID, 1, 2, 4, 2);
    fake.picture(0x0a0b0c, 14, 2, 4, 3);
    fake.fire("render");
    frames.settle();
    expect(renderer.liveDecorations).toBe(5);
    renderer.setTheme("#112233");
    const live = fake.decorations.filter((d) => !d.disposed);
    expect(live.map((d) => d.opts.marker.line).sort((a, b) => a - b)).toEqual([1, 2, 14, 15, 16]);
    expect(live.every((d) => d.opts.foregroundColor === "#112233")).toBe(true);
  });

  it("dispose removes overlay and all subscriptions", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 1, 2, 4, 2);
    renderer.render();
    expect(fake.screen.querySelector(".kbgfx-overlay")).not.toBeNull();
    expect(fake.listenerCount).toBe(2);
    renderer.dispose();
    expect(fake.screen.querySelector(".kbgfx-overlay")).toBeNull();
    expect(fake.listenerCount).toBe(0);
    expect(fake.liveDecorations).toBe(0);
    // Idempotent, and a late event is a no-op.
    renderer.dispose();
    fake.fire("render");
    expect(fake.screen.querySelector(".kbgfx-overlay")).toBeNull();
  });

  it("no work when no placeholder cell", () => {
    const { fake, renderer, measured } = setup();
    fake.text(0, 0, "just text");
    renderer.render();
    fake.fire("render");
    expect(measured()).toBe(0);
    expect(fake.markers).toHaveLength(0);
    expect(fake.decorations).toHaveLength(0);
    expect(fake.screen.querySelector(".kbgfx-clip")).toBeNull();
    expect(renderer.stats.frames).toBe(0);
  });

  it("repaints on the terminal render event", () => {
    const { fake, renderer } = setup();
    fake.picture(ID, 0, 0, 2, 2);
    fake.fire("render");
    expect(clips(fake)).toHaveLength(1);
    expect(renderer.stats.frames).toBe(1);
  });

  it("hitTest finds only loaded pictures", async () => {
    const { fake, renderer, defs, media } = setup();
    defs.apply(def());
    fake.picture(ID, 1, 2, 4, 3);
    renderer.render();
    // Not loaded yet: a neutral box is not an openable picture.
    expect(renderer.hitTest(5, 5)).toBeNull();
    await media.load(SHA);
    renderer.render();
    const clip = clips(fake)[0];
    clip.getBoundingClientRect = () =>
      ({ left: 20, top: 20, right: 60, bottom: 80, width: 40, height: 60 }) as DOMRect;
    expect(renderer.hitTest(30, 30)).toBe(ID);
    expect(renderer.hitTest(200, 30)).toBeNull();
  });
});

describe("normalizeBg", () => {
  it("normalises css colours to #rrggbb", () => {
    expect(normalizeBg("#ABCDEF")).toBe("#abcdef");
    expect(normalizeBg("#abc")).toBe("#aabbcc");
    expect(normalizeBg("#11223344")).toBe("#112233");
    expect(normalizeBg("rgb(1, 2, 3)")).toBe("#010203");
    expect(normalizeBg("rgba(255, 128, 0, 0.5)")).toBe("#ff8000");
    expect(normalizeBg("")).toBe("#000000");
    expect(normalizeBg("not a colour")).toBe("#000000");
  });
});
