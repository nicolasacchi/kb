import { defineConfig, devices } from "@playwright/test";
import type { ReporterDescription } from "@playwright/test";
import { PORT_OFFSET } from "./helpers";

// V72-C3 — GitHub-hosted CI runners are load, not logic: with 282 specs
// (chromium+firefox) on a shared hosted runner, one random `expect` a run
// crosses the 5s default budget while the other 281 pass — a DIFFERENT spec
// each time (evidence: run 34032948454 lost spa-comments.spec.ts:1238 under
// firefox on a `toBeVisible` timeout; run 34044510928 lost
// spa-newtab.spec.ts:39 under chromium on a `toHaveURL` timeout; a
// from-scratch local investigation of the first found no product defect and
// 8/8 local reruns passed). Neither spec has EVER failed twice, so this is
// resource contention, not a real bug — widening the budget and absorbing
// one retry is honest here in a way it would not be if a spec recurred.
const isCI = !!process.env.CI;

// T25 — the terminal end-to-end spec runs ONLY in the opt-in `terminal-stack`
// projects (KB_E2E_TERMINAL=1, real tmux + tap + kb-termd; see
// terminal-stack/README.md). Every default project ignores it.
const TERMINAL_STACK = process.env.KB_E2E_TERMINAL === "1";
const STACK_SPEC = /spa-terminal-stack(-files|-alt|-holder)?\.spec\.ts/;

// T17 - the phone terminal spec runs on the phone projects only.
const PHONE_SPEC = /spa-terminal(s-hub)?-phone(-direct)?\.spec\.ts/;

// v0.44 F1 -- when KB_WITNESS_DIR is set (CI), ALSO write Playwright's JSON
// report there. scripts/ci/witness.py decides the lane from that file
// (unexpected == 0 and executed >= the ci/test-floors.toml floor), not from
// the process exit code, which `| tee` and friends can fake. `list` stays so
// the live log is unchanged; `github` turns a retried-then-passed spec into a
// job-summary annotation (a retry must stay VISIBLE, never a silent green).
const reporters: ReporterDescription[] = [["list"]];
if (isCI) reporters.push(["github"]);
if (process.env.KB_WITNESS_DIR) {
  // T25 — the opt-in terminal lane writes its own report so the default e2e
  // witness (pw-e2e.json) is never overwritten or double-counted.
  const report = TERMINAL_STACK ? "pw-term-e2e.json" : "pw-e2e.json";
  reporters.push(["json", { outputFile: `${process.env.KB_WITNESS_DIR}/${report}` }]);
}

/** Chromium flags of the T15 picture projects: the shared host mapping plus SwiftShader WebGL. */
const GFX_ARGS = [
  "--host-resolver-rules=MAP kb-host.test 127.0.0.1",
  "--use-angle=swiftshader",
  "--use-gl=angle",
  "--enable-unsafe-swiftshader",
  "--ignore-gpu-blocklist",
  "--enable-webgl",
];

/**
 * Playwright config for kb's iframe + SSE smoke. The test boots the kb-server
 * binary via globalSetup (tests/e2e/global-setup.ts) and tears it down in
 * globalTeardown.
 */
export default defineConfig({
  testDir: ".",
  testMatch: /.*\.spec\.ts/,
  // Playwright deletes this directory when a run starts, so a second run beside
  // the first needs its own.
  outputDir: PORT_OFFSET ? `test-results-${PORT_OFFSET}` : "test-results",
  timeout: 60_000,
  // CI-only widening of the PER-ASSERTION budget (load, not a logic change):
  // doubles the 5s default so a slow-under-contention `expect` on a hosted
  // runner has room to resolve. Local runs keep Playwright's 5s default.
  expect: {
    timeout: isCI ? 10_000 : 5_000,
    // OL F1: ARIA goldens and screenshots both live under __snapshots__/
    // (CI uploads that directory); screenshots tolerate 2% pixel drift.
    // web-code/e2e/playwright.config.ts uses the same ARIA template but keeps
    // its screenshots in visual/.
    toMatchAriaSnapshot: {
      pathTemplate: "__snapshots__/{testFilePath}/{arg}{ext}",
    },
    toHaveScreenshot: {
      pathTemplate: "__snapshots__/{testFilePath}/{arg}{-projectName}{ext}",
      maxDiffPixelRatio: 0.02,
      animations: "disabled",
    },
  },
  fullyParallel: false, // single daemon per run
  workers: 1,
  // CI gets exactly one retry to absorb a hosted-runner-load stall rather
  // than blocking a merge on it — but the retry must stay VISIBLE, never a
  // silent green: `list` still prints every spec's result, and `github`
  // turns a retried-then-passed spec into a job-summary annotation (Playwright
  // reports it as "flaky", not "passed"). Local runs get zero retries, so a
  // real local failure still fails loud on the first try.
  retries: isCI ? 1 : 0,
  reporter: reporters,
  globalSetup: require.resolve("./global-setup.ts"),
  globalTeardown: require.resolve("./global-teardown.ts"),
  use: {
    actionTimeout: 10_000,
    navigationTimeout: 15_000,
    trace: "retain-on-failure",
    headless: true,
    // Map a synthetic DNS-name host onto the loopback daemon. The
    // identity-mismatch specs need a non-IP-literal parent to exercise
    // verifyAgainstIdentity's cross-check (it skips IP-literal parents,
    // where the window.location heuristic can't recover a DNS suffix).
    launchOptions: {
      args: ["--host-resolver-rules=MAP kb-host.test 127.0.0.1"],
    },
  },
  projects: [
    {
      name: "chromium",
      testIgnore: [STACK_SPEC, PHONE_SPEC],
      // The T15 picture specs run only in the chromium-gfx-dpr* projects below.
      grepInvert: /@gfx/,
      use: { ...devices["Desktop Chrome"] },
    },
    // T15 - kitty placeholder pictures. WebGL runs on SwiftShader (CI has no
    // GPU), so these prove the raster path, not a real GPU. Project-level
    // `launchOptions` REPLACE the shared ones, so the host-resolver rule is
    // repeated here. DPR 2/3 need a REAL --force-device-scale-factor (an
    // emulated deviceScaleFactor never reaches the ResizeObserver
    // devicePixelContentBoxSize that @xterm/addon-webgl sizes its canvas from),
    // hence viewport:null + an explicit window size and no deviceScaleFactor.
    {
      name: "chromium-gfx-dpr1",
      testIgnore: [STACK_SPEC, PHONE_SPEC],
      grep: /@gfx-dpr1/,
      use: {
        ...devices["Desktop Chrome"],
        launchOptions: { args: GFX_ARGS },
      },
    },
    {
      name: "chromium-gfx-dpr2",
      testIgnore: [STACK_SPEC, PHONE_SPEC],
      grep: /@gfx-dpr2/,
      use: {
        ...devices["Desktop Chrome"],
        viewport: null,
        deviceScaleFactor: undefined,
        launchOptions: { args: [...GFX_ARGS, "--force-device-scale-factor=2", "--window-size=900,620"] },
      },
    },
    {
      name: "chromium-gfx-dpr3",
      testIgnore: [STACK_SPEC, PHONE_SPEC],
      grep: /@gfx-dpr3/,
      use: {
        ...devices["Desktop Chrome"],
        viewport: null,
        deviceScaleFactor: undefined,
        launchOptions: { args: [...GFX_ARGS, "--force-device-scale-factor=3", "--window-size=900,620"] },
      },
    },
    // A GECKO slice, not a second full suite. It exists because the
    // selection→comment path is the one place where an engine's own event
    // ORDERING is the product: Gecko collapses a text selection before the
    // `click` that caused it, where Blink collapses after — a W3C-documented
    // divergence that no amount of Chromium coverage can surface. Running
    // those specs (and only those) under Firefox is what turns "we think this
    // works on Gecko" into a check.
    //
    // Scoped by `grep` on a `@selection` marker in the describe titles rather
    // than by file: spa-comments.spec.ts also holds identity / origin-check
    // specs that depend on the Chromium-only `--host-resolver-rules` flag
    // below, and those must not run here.
    {
      name: "firefox",
      testIgnore: [STACK_SPEC, PHONE_SPEC],
      grep: /@selection/,
      use: {
        ...devices["Desktop Firefox"],
        // Touch emulation so the mobile-shaped specs exercise the same
        // coarse-pointer branches they do under chromium.
        hasTouch: true,
        // OVERRIDE, not extend: the shared `use.launchOptions` above carries
        // `--host-resolver-rules`, a Chromium switch. Firefox rejects unknown
        // command-line arguments outright, so the whole browser fails to
        // launch if this inherits. The specs in this project's grep all talk
        // to 127.0.0.1 directly, so they need no host mapping.
        launchOptions: {},
      },
    },
    // T25 - the real-stack terminal lane. Present only when the term-e2e job
    // opts in; workers stay 1 and the retry policy is the shared one above.
    // DPR 2 is a REAL --force-device-scale-factor launch arg (an emulated
    // deviceScaleFactor never reaches xterm's device-pixel sizing), hence its
    // own project with viewport:null and an explicit window size.
    ...(TERMINAL_STACK
      ? [
          {
            name: "terminal-stack",
            testMatch: STACK_SPEC,
            grepInvert: /@dpr2/,
            use: { ...devices["Desktop Chrome"] },
          },
          {
            name: "terminal-stack-dpr2",
            testMatch: STACK_SPEC,
            grep: /@dpr2/,
            use: {
              ...devices["Desktop Chrome"],
              viewport: null,
              deviceScaleFactor: undefined,
              launchOptions: {
                args: [
                  "--host-resolver-rules=MAP kb-host.test 127.0.0.1",
                  "--force-device-scale-factor=2",
                  "--window-size=900,700",
                ],
              },
            },
          },
        ]
      : []),
    // T17 - the phone terminal view. Only spa-terminal-phone.spec.ts runs on
    // these three projects (and the two projects above ignore that file, so
    // their counts do not move). Touch is on; the Chromium ones keep the
    // shared launch args, WebKit must override them like firefox does (the
    // host-resolver switch is Chromium-only).
    {
      name: "chromium-pixel7",
      testMatch: PHONE_SPEC,
      use: { ...devices["Pixel 7"], hasTouch: true },
    },
    {
      name: "chromium-iphone15",
      testMatch: PHONE_SPEC,
      use: (() => {
        // An iPhone-shaped viewport and UA on Chromium: drop the WebKit default.
        const { defaultBrowserType: _ignored, ...iphone } = devices["iPhone 15"];
        void _ignored;
        return { ...iphone, browserName: "chromium" as const, hasTouch: true };
      })(),
    },
    {
      name: "webkit-iphone15",
      testMatch: PHONE_SPEC,
      use: { ...devices["iPhone 15"], hasTouch: true, launchOptions: {} },
    },
  ],
});
