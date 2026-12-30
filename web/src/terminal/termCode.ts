// The two pieces of code a terminal's own page is drawn with: the route and the terminal panel.
//
// `lazy(() => import(...))` always shows its stand-in once, also for a module that is long there: the import
// answers one tick later, React has committed the stand-in by then, and keeps it for 300 ms at least. So a load
// that is done is remembered here, and `lazy` gets it on the spot (`openLink.ts` waits for it before the first
// render). Everywhere else this is the plain `lazy(() => import(...))`: the code is fetched when it is drawn.
//
// In the entry chunk: every import here is dynamic (no-static-xterm.test.ts).

export interface HeldCode<M> {
  /** Fetch it. A failure is not remembered: the next call asks again. */
  load(): Promise<M>;
  /** For `React.lazy`. */
  forLazy(): Promise<M>;
}

export function heldCode<M>(ask: () => Promise<M>): HeldCode<M> {
  let here: { module: M } | null = null;
  const load = (): Promise<M> =>
    ask().then((module) => {
      here = { module };
      return module;
    });
  const forLazy = (): Promise<M> => {
    if (here === null) return load();
    const { module } = here;
    // React asks for a thenable, not for a Promise, and one that answers at once is not waited for.
    const now = { then: (ok: (m: M) => void): void => ok(module) };
    return now as unknown as Promise<M>;
  };
  return { load, forLazy };
}

export const termPageCode = heldCode(() => import("../routes/termPage"));
export const termPanelCode = heldCode(() => import("./TerminalPanel.lazy"));
