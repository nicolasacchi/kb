import type { Page } from "@playwright/test";
import { REPO_NAME } from "./helpers";

// PH2-CFIND - a route-mocked `GET /api/session-diff`. The e2e daemon runs with transcripts disabled, so the
// real route never answers and the Session diff page cannot be reached without a mock. Both the probe and the
// touch-target spec read the same body so they measure the same page. Synthetic content only.

export const MOCK_SID = "pf-session-0001";
/** A 120-char path: the Session diff must not scroll sideways because of it. */
export const LONG_PATH = `${"deeply-nested-directory/".repeat(4)}${"x".repeat(24)}.rb`;

/** 130 chars with no break opportunity at all. */
export const LONG_PATH_NOBREAK = `${"y".repeat(127)}.rb`;

export const SESSION_DIFF_PATH = `/session/${MOCK_SID}/diff?repo=${REPO_NAME}`;

export async function mockSessionDiff(page: Page, mode: "ok" | "refused" = "ok"): Promise<void> {
  await page.route("**/api/session-diff**", async (route) => {
    if (mode === "refused") {
      await route.fulfill({ status: 403, contentType: "application/json", body: JSON.stringify({ error: "loopback only" }) });
      return;
    }
    const body = {
      version: "session-diff/1",
      session_id: MOCK_SID,
      display_name: "Probe session with a rather long human readable title that has to clamp",
      segments: [
        { kind: "prompt", ts: 1_700_000_000_000, uuid: "u1", text: "Please refactor the thing. ".repeat(12) },
        {
          kind: "commits",
          commits: [
            {
              sha: "0123456789abcdef0123456789abcdef01234567",
              repo: REPO_NAME,
              subject: "refactor: a commit subject that is long enough to need wrapping on a narrow phone column",
              author: "Probe Author",
              diffed: true,
              insertions: 3,
              deletions: 1,
              files: [{ path: LONG_PATH, insertions: 3, deletions: 1, binary: false }],
            },
          ],
        },
        { kind: "uncommitted", files: [LONG_PATH_NOBREAK], turns: [] },
      ],
      repos_touched: [REPO_NAME],
      totals: { commits: 1, commits_diffed: 1, files: 2, insertions: 3, deletions: 1 },
      commits_status: { status: "ok" },
    };
    await route.fulfill({ status: 200, contentType: "application/json", body: JSON.stringify(body) });
  });
}
