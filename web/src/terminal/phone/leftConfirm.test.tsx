// @vitest-environment jsdom
// TERMLEFT: the real checkbox wiring of the Left confirm, driven in jsdom.

import { act } from "react";
import { beforeEach, describe, expect, it } from "vitest";
import type { ConfirmOptions } from "../../components/ConfirmProvider";
import { confirmLeft } from "./leftConfirm";
import { mount } from "./driveTestkit";

const copy = { title: "t", body: "b", confirmLabel: "Send", danger: false } as never;

/** A confirm that mounts the body, optionally clicks the real box, then resolves `answer`. */
const fake = (tick: boolean, answer: boolean) => async (o: ConfirmOptions): Promise<boolean> => {
  const mm = mount(<>{o.body}</>);
  const box = mm.host.querySelector<HTMLInputElement>('[data-testid="kb-drive-left-noask"]')!;
  expect(box.checked).toBe(false);
  if (tick) act(() => box.click());
  mm.unmount();
  return answer;
};

describe("confirmLeft", () => {
  beforeEach(() => localStorage.clear());
  it("a real click on the box then Confirm stores the suppression", async () => {
    expect(await confirmLeft(fake(true, true), copy, "t1")).toBe(true);
    expect(localStorage.getItem("kb.term.leftok.t1")).toBe("1");
  });
  it("a real click on the box then Cancel stores nothing", async () => {
    expect(await confirmLeft(fake(true, false), copy, "t2")).toBe(false);
    expect(localStorage.getItem("kb.term.leftok.t2")).toBeNull();
  });
  it("confirming without the box stores nothing", async () => {
    await confirmLeft(fake(false, true), copy, "t3");
    expect(localStorage.getItem("kb.term.leftok.t3")).toBeNull();
  });
});
