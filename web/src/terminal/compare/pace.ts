// One timer for the reads of all columns, instead of one each: they are polled in the same moment, and with no
// column to poll there is no timer (`useConvTail` joins only while its agent works and the page is in sight).

import type { TailPace } from "../../hooks/useConvTail";

export function createPace(): TailPace {
  const members = new Set<{ everyMs: number; left: number; poll: () => void }>();
  let timer: number | undefined;
  let step = 0;

  const tick = (): void => {
    for (const m of [...members]) {
      m.left -= step;
      if (m.left > 0) continue;
      m.left = m.everyMs;
      m.poll();
    }
  };
  /** The timer runs as often as the most eager member wants. */
  const settle = (): void => {
    const next = members.size === 0 ? 0 : Math.min(...[...members].map((m) => m.everyMs));
    if (next === step) return;
    step = next;
    window.clearInterval(timer);
    timer = next === 0 ? undefined : window.setInterval(tick, next);
  };

  return (everyMs, poll) => {
    const member = { everyMs, left: everyMs, poll };
    members.add(member);
    settle();
    return () => {
      members.delete(member);
      settle();
    };
  };
}
