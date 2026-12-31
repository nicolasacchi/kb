// Where the picture lies in its room, zoomed and moved. Pure. All in CSS pixels of kb's own page.

export interface Size {
  w: number;
  h: number;
}
export interface Point {
  x: number;
  y: number;
}
/** `zoom` 1 shows the whole picture. `x`, `y`: how far it is moved to the left and up; 0 where it fits. */
export interface Lens {
  zoom: number;
  x: number;
  y: number;
}

export const WHOLE: Lens = { zoom: 1, x: 0, y: 0 };
export const ZOOM_MAX = 6;
/** What the zoom button of the phone goes to. */
export const ZOOM_STEP = 2.5;
/** What the daemon takes, in device pixels. */
export const VIEW_PX = { min: 160, max: 2560 } as const;
const PART = 65_535;

const clamp = (v: number, lo: number, hi: number): number => Math.min(hi, Math.max(lo, v));

/** The picture at zoom 1: as large as the room lets it be, whole. */
export function fitted(room: Size, page: Size): Size {
  if (page.w <= 0 || page.h <= 0) return { w: 0, h: 0 };
  const k = Math.min(room.w / page.w, room.h / page.h);
  return { w: page.w * k, h: page.h * k };
}

export interface Box extends Size {
  left: number;
  top: number;
}

/** Where the picture is drawn in the room. Where it is smaller than the room it stands in the middle, at the top. */
export function boxOf(room: Size, page: Size, lens: Lens): Box {
  const f = fitted(room, page);
  const w = f.w * lens.zoom;
  const h = f.h * lens.zoom;
  return { w, h, left: w <= room.w ? (room.w - w) / 2 : -lens.x, top: h <= room.h ? 0 : -lens.y };
}

/** The lens held to the picture: never past its edges. */
export function held(room: Size, page: Size, lens: Lens): Lens {
  const f = fitted(room, page);
  const zoom = clamp(lens.zoom, 1, ZOOM_MAX);
  return { zoom, x: clamp(lens.x, 0, Math.max(0, f.w * zoom - room.w)), y: clamp(lens.y, 0, Math.max(0, f.h * zoom - room.h)) };
}

/** Zoom so that what is under `at` stays under it. */
export function zoomAt(room: Size, page: Size, lens: Lens, zoom: number, at: Point): Lens {
  const now = boxOf(room, page, lens);
  if (now.w === 0) return lens;
  const z = clamp(zoom, 1, ZOOM_MAX);
  const k = z / lens.zoom;
  return held(room, page, { zoom: z, x: (at.x - now.left) * k - at.x, y: (at.y - now.top) * k - at.y });
}

/** Move the picture with the finger. `left`: what it could not go, because an edge was there. */
export function drag(room: Size, page: Size, lens: Lens, by: Point): { lens: Lens; left: Point } {
  const next = held(room, page, { ...lens, x: lens.x - by.x, y: lens.y - by.y });
  return { lens: next, left: { x: by.x - (lens.x - next.x), y: by.y - (lens.y - next.y) } };
}

/** The place in the picture, 0 to 65535 each way; null beside it. */
export function partOf(room: Size, page: Size, lens: Lens, at: Point): Point | null {
  const b = boxOf(room, page, lens);
  if (b.w === 0) return null;
  const x = (at.x - b.left) / b.w;
  const y = (at.y - b.top) / b.h;
  if (x < 0 || x > 1 || y < 0 || y > 1) return null;
  return { x: Math.round(x * PART), y: Math.round(y * PART) };
}

/** CSS pixels of the page for one of kb's own. */
export function perPixel(room: Size, page: Size, lens: Lens): number {
  const f = fitted(room, page);
  return f.w === 0 ? 1 : page.w / (f.w * lens.zoom);
}

/** The lens that shows the place `part` of the picture, moved no further than it must be. */
export function reveal(room: Size, page: Size, lens: Lens, part: Point): Lens {
  const l = held(room, page, lens);
  const b = boxOf(room, page, l);
  const edge = Math.min(48, room.w / 4, room.h / 4);
  const x = (part.x / PART) * b.w;
  const y = (part.y / PART) * b.h;
  return held(room, page, {
    ...l,
    x: clamp(l.x, x + edge - room.w, x - edge),
    y: clamp(l.y, y + edge - room.h, y - edge),
  });
}

/** What the socket is told: the room in device pixels, the zoom counted in. */
export function askedSize(room: Size, zoom: number, dpr: number): Size {
  const px = (v: number): number => clamp(Math.round(v * zoom * dpr), VIEW_PX.min, VIEW_PX.max);
  return { w: px(room.w), h: px(room.h) };
}
