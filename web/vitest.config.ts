import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

// Pin the timezone to UTC for EVERY launch path, not just `npm test`. The
// `npm test` script also sets `TZ=UTC`, but a bare `npx vitest` or an IDE
// Vitest runner bypasses the package.json script and would inherit the host
// TZ — flaking the calendar helpers in lib/time.ts (getHours/getDate are
// local-time). This line runs in the main vitest process before any worker
// spawns, so workers inherit TZ=UTC regardless of how vitest was invoked.
process.env.TZ = "UTC";

// Every test file runs in a fresh fork (isolation stays on: the suites mock
// modules and stub globals), and a fresh fork recompiles jsdom / react-dom /
// RTL from source unless Node's on-disk compile cache is enabled. Forks
// inherit process.env, so a default set here (never over a caller's choice)
// covers every launch path, like the TZ pin above.
process.env.NODE_COMPILE_CACHE ??= fileURLToPath(new URL("./node_modules/.cache/node-compile", import.meta.url));

// Unit-test harness for the SPA's pure logic — the config deep-merge
// (api/config.ts `mergeConfig`), the card derivations (lib/derive.ts),
// the gallery sort/group helpers (lib/sort.ts), and the small permalink
// / formatting helpers. None of these touch the DOM, so `node` is the
// default environment — jsdom would only slow the run and pull in a heavy
// dep for the majority of tests that don't need it.
//
// MI-W3.R — `.test.tsx` files (React-Testing-Library component tests, e.g.
// routes/memory.test.tsx, components/ProposalRow.test.tsx) opt into jsdom
// per-file via a `// @vitest-environment jsdom` pragma comment at the top of
// the file, rather than flipping the default here — every existing `.ts`
// test stays on the fast `node` environment unchanged.
//
// Timezone is pinned to UTC by the `npm test` script (`TZ=UTC vitest`)
// so the calendar-derived helpers in lib/time.ts assert deterministically
// on a dev box and in CI alike. Tests are colocated as `*.test.ts(x)` next
// to their sources; they're picked up here and by `tsc -b` typecheck, and
// never enter the vite production bundle (unreachable from the entries).
//
// v0.44 F1 -- KB_WITNESS_DIR (set in CI) adds vitest's JSON reporter so
// scripts/ci/witness.py can decide the lane from the report (failed == 0 and
// executed >= the ci/test-floors.toml floor), not from the exit code alone.
const witnessDir = process.env.KB_WITNESS_DIR;
export default defineConfig({
  // Mirrors vite.config.ts: ui/ is a source dir outside this app's root, so its
  // files must resolve react / react-dom from THIS app's node_modules.
  resolve: {
    alias: { "@kb/ui": fileURLToPath(new URL("../ui/src", import.meta.url)) },
    dedupe: ["react", "react-dom"],
  },
  // jsdom-environment files outside the app root are fetched via /@fs/, which
  // the dev-server fs guard rejects unless ui/ is allowed (vite.config.ts does this too).
  server: { fs: { allow: [".", "../ui"] } },
  test: {
    ...(witnessDir
      ? { reporters: ["default", "json"], outputFile: { json: `${witnessDir}/vitest-web.json` } }
      : {}),
    environment: "node",
    // What jsdom answers on its own and the DOM tests do not ask for.
    setupFiles: ["../ui/src/testing/jsdom.setup.ts"],
    include: ["src/**/*.test.ts", "src/**/*.test.tsx", "../ui/src/**/*.test.ts", "../ui/src/**/*.test.tsx"],
    clearMocks: true,
    // The worker count stays at vitest's default (cpus-1). With all four cores
    // of a hosted runner in use, one run of four failed
    // hooks/snooze.dom.test.tsx, which reads document.title right after a real
    // 600 ms timer fires. Not shown to be the cause; the extra worker's gain
    // was never measured apart from the compile cache, so it does not stay.
  },
});
