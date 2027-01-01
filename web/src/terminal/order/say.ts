// One quiet line for a screen reader: where a row went. It is not drawn.

import "./order.css";

let line: HTMLElement | null = null;
let timer: ReturnType<typeof setTimeout> | undefined;

export function say(text: string): void {
  if (line === null || !line.isConnected) {
    line = document.createElement("div");
    line.className = "kb-order__say";
    line.dataset.testid = "order-say";
    line.setAttribute("aria-live", "polite");
    document.body.append(line);
  }
  const at = line;
  at.textContent = "";
  clearTimeout(timer);
  // The region has to be there, and empty, before it says something: the same words twice are said twice.
  timer = setTimeout(() => {
    at.textContent = text;
  }, 50);
}
