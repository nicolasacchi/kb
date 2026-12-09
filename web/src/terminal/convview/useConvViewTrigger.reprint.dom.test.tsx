// @vitest-environment jsdom
// OMP-CONV - a full reprint of the transcript (an omp terminal re-renders everything
// after a resize rebuild) must never open the Conversation view by itself. The fake
// terminal replays the SHAPE of three consecutive full renders (initial, two resize
// rebuilds): baseY and viewportY drop to zero and regrow, with one stretch where the
// viewport lags the base. The numbers are synthetic. A reprint landing inside the 400 ms
// window of a real gesture is the live check's question, not this test's.

import { afterEach, describe, expect, it } from "vitest";
import { FakeTerm } from "./fakeTerm.testkit";
import { attachConvViewTrigger, type ConvViewTrigger } from "./useConvViewTrigger";

let cleanup: Array<() => void> = [];
afterEach(() => {
  for (const c of cleanup) c();
  cleanup = [];
  document.body.innerHTML = "";
});

function fire(t: FakeTerm): void {
  for (const l of [...t.listeners]) l();
}

/** One full render: the buffer is rebuilt from zero and regrows, ending at the bottom. */
function reprint(t: FakeTerm): void {
  t.baseY = 0;
  t.viewportY = 0;
  fire(t);
  for (let i = 1; i <= 6; i += 1) {
    t.baseY += 40;
    t.viewportY = t.baseY;
    fire(t);
    if (i === 3) {
      t.viewportY = t.baseY - 30; // the viewport lags the base mid-rebuild
      fire(t);
      t.viewportY = t.baseY;
      fire(t);
    }
  }
}

function rig() {
  const shell = document.createElement("section");
  shell.className = "kb-termshell";
  shell.innerHTML = `<div class="kb-term"><div class="kb-term__bar"></div><div class="xterm"></div></div>`;
  document.body.append(shell);
  const term = new FakeTerm(24, 0, shell.querySelector<HTMLElement>(".xterm")!);
  const clock = { t: 0 };
  const r = { opened: 0 };
  const trigger: ConvViewTrigger = attachConvViewTrigger({
    termRef: { current: term },
    scopeEl: shell,
    enabled: true,
    now: () => clock.t,
    gates: () => ({ raw: false, ineligible: false, blocked: false, stale: false, harnessOk: true }),
    onOpen: () => void (r.opened += 1),
  });
  cleanup.push(() => trigger.dispose());
  return { term, clock, r, trigger, chrome: shell.querySelector<HTMLElement>(".kb-term__bar")! };
}

describe("a full reprint", () => {
  it("never opens with no gesture, across three consecutive renders", () => {
    const { term, clock, r } = rig();
    for (let n = 0; n < 3; n += 1) {
      reprint(term);
      clock.t += 1000;
    }
    expect(r.opened).toBe(0);
  });

  it("never opens after the intent window of one upward wheel has expired", () => {
    const { term, clock, r, chrome, trigger } = rig();
    reprint(term);
    clock.t = 1000;
    chrome.dispatchEvent(new WheelEvent("wheel", { deltaY: -100, bubbles: true, cancelable: true }));
    expect(trigger.armed).toBe(true);
    clock.t = 1500; // 500 ms later: INTENT_WINDOW_MS (400) has lapsed
    expect(trigger.armed).toBe(false);
    reprint(term);
    expect(r.opened).toBe(0);
  });
});
