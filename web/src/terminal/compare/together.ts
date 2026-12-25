// Scrolling one column scrolls the others by the same way: at the same height a reader sees the same part of answers
// that are built alike. A shorter one waits at its end.

/** `lead` was scrolled: `all` go where it is. The moves this makes are not taken for the reader's own. */
export function scrollTogether(): (lead: HTMLElement, all: readonly HTMLElement[]) => void {
  const moved = new WeakMap<HTMLElement, number>();
  return (lead, all) => {
    const mine = moved.get(lead);
    moved.delete(lead);
    if (mine !== undefined && Math.abs(lead.scrollTop - mine) < 1) return;
    for (const box of all) {
      if (box === lead) continue;
      const was = box.scrollTop;
      box.scrollTop = lead.scrollTop;
      if (box.scrollTop !== was) moved.set(box, box.scrollTop);
    }
  };
}
