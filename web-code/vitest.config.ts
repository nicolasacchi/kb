import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

// Pin the timezone to UTC for every launch path — mirrors kb's own
// web/vitest.config.ts rationale (a bare `npx vitest`/IDE runner bypasses
// the package.json script's `TZ=UTC` prefix otherwise).
process.env.TZ = "UTC";

// Every test file runs in a fresh fork, which recompiles its dependencies
// (react-dom, jsdom for the pragma files) from source unless Node's on-disk
// compile cache is enabled. Forks inherit process.env, so a default set here
// (never over a caller's choice) covers every launch path -- same reasoning as
// web/vitest.config.ts.
process.env.NODE_COMPILE_CACHE ??= fileURLToPath(new URL("./node_modules/.cache/node-compile", import.meta.url));

// Unit-test harness for the SPA's pure logic: highlight-span → CM6
// decoration mapping, tree data transforms, breadcrumb/ref derivations,
// unified-diff parsing. None of these touch the DOM, so `node` is the
// right environment (same reasoning as kb's own web/vitest.config.ts).
// Tests are colocated as `*.test.ts` next to their sources. A handful of
// these `*.test.ts` files DO render a real component tree (e.g.
// `components/prose/ProseBlock.test.ts`, `components/home/
// RepoCard.catchingUp.test.ts`) via `react-dom/server`'s
// `renderToStaticMarkup` — that runs fine under plain `node` (it is the
// SSR path, no DOM needed) and is this repo's established way to pin
// rendered markup without React Testing Library; a smaller set instead
// opts a single file into `jsdom` via a `// @vitest-environment jsdom`
// pragma comment for the rare case that needs real DOM events
// (`components/hierarchy/HierarchyPanel.close.test.ts`).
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
      ? { reporters: ["default", "json"], outputFile: { json: `${witnessDir}/vitest-web-code.json` } }
      : {}),
    environment: "node",
    // What jsdom answers on its own and the DOM tests do not ask for.
    setupFiles: ["../ui/src/testing/jsdom.setup.ts"],
    include: ["src/**/*.test.ts", "../ui/src/**/*.test.ts", "../ui/src/**/*.test.tsx"],
    clearMocks: true,
  },
});
