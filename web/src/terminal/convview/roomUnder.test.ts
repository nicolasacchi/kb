// WAYS-BUTTON - the end of the conversation goes and nothing on the screen moves.
import { expect, it } from "vitest";
import { roomStill, roomUnder } from "./roomUnder";

it("the end of what is left stands where the first turn that went stood", () => {
  // 1000 px are left, 1000 without anything under them; the turn stood 300 px under the edge of a 500 px list.
  expect(roomUnder(300, { end: 1000, full: 1000, height: 500 })).toEqual({ top: 700, room: 200 });
});

it("needs no room where what is under the turns fills the list", () => {
  expect(roomUnder(300, { end: 1000, full: 1400, height: 500 })).toEqual({ top: 700, room: 0 });
});

it("at the very top there is nothing to scroll away", () => {
  expect(roomUnder(300, { end: 100, full: 100, height: 500 })).toEqual({ top: 0, room: 400 });
});

it("has no place for a turn that was not on the screen", () => {
  const box = { end: 1000, full: 1000, height: 500 };
  expect([null, -1, 500].map((top) => roomUnder(top, box))).toEqual([null, null, null]);
});

it("a line that comes under the list takes from the room, so the text stays", () => {
  expect(roomStill(700, { full: 1000, height: 460 })).toBe(160);
  expect(roomStill(700, { full: 1000, height: 500 })).toBe(200);
  expect(roomStill(400, { full: 1000, height: 460 })).toBe(0);
});
