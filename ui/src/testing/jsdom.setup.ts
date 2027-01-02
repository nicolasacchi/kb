// Vitest setup of both SPAs, for the files that run in jsdom.
//
// The DOM tests are written against a page with no media queries, no pointer
// capture, no screen size and no focus until something takes it. jsdom 31
// answers all four with values of its own: a 1024 x 768 screen with a mouse and
// a light scheme, `setPointerCapture` that throws for the pointer id testing
// library sends, and `hasFocus()` true from the start. Taken out here, so that
// what a test does not set up does not decide which branch it takes. A test
// that wants one of them stubs it itself.

if (typeof window !== "undefined" && typeof Element !== "undefined") {
  delete (window as Partial<Window>).matchMedia;

  for (const name of ["setPointerCapture", "releasePointerCapture", "hasPointerCapture"]) {
    delete (Element.prototype as unknown as Record<string, unknown>)[name];
  }

  const screen = Object.getPrototypeOf(window.screen) as object;
  for (const name of ["width", "height", "availWidth", "availHeight"]) {
    Object.defineProperty(screen, name, { configurable: true, get: () => 0 });
  }

  Document.prototype.hasFocus = function hasFocus(this: Document) {
    return this.activeElement !== null && this.activeElement !== this.body;
  };
}
