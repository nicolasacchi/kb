// @vitest-environment jsdom
// PHONEMIN: the landscape Fit control (always rendered, shown by drive.css's landscape block) runs the
// same single take-size as the head row's Fit and never takes focus.
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import type { TermRow } from "../../api/terms";
import { DriveDock } from "./DriveDock";
import { effectiveBody } from "../commands/settings/commandsFake.testkit";
import { EMPTY_OVERLAY } from "../commands/settings/overlayOps";
import { TERM_COMMANDS_KEY } from "../commands/settings/useTermCommands";
import type { PhoneMeasure } from "./fitPhone";
import { byId, click, mount, rigFetch, settle, type FetchRig, type Mounted } from "./driveTestkit";

const confirmMock = vi.fn(async () => true);
vi.mock("../../components/ConfirmProvider", () => ({ useConfirm: () => confirmMock }));
vi.mock("../../hooks/useLiveSessions", () => ({ useLiveSessions: () => ({ rows: [], loading: false }) }));

const MEASURE: PhoneMeasure = { visibleWidth: 390, visibleHeight: 400, cellWidth: 7.2, cellHeight: 17 };
const row = { id: "abcd1234", harness: "omp", bracket_paste_flag: true, grid_owner: null, session_id: "sid-1" } as unknown as TermRow;

let m: Mounted | null = null;
let rig: FetchRig;
beforeEach(() => {
  rig = rigFetch();
});
afterEach(() => {
  m?.unmount();
  m = null;
  cleanup();
  vi.unstubAllGlobals();
});

// CMDKEYS: the chips read the command catalogue; a fresh cached copy keeps this test's fetch rig to its own calls.
function seededClient(): QueryClient {
  const qc = new QueryClient();
  qc.setQueryData(TERM_COMMANDS_KEY, effectiveBody(0, EMPTY_OVERLAY));
  return qc;
}

function dock(compact = false) {
  m = mount(
    <QueryClientProvider client={seededClient()}>
      <DriveDock termId="abcd1234" harness="omp" viewer="ws-abc1234567" row={row} measure={() => MEASURE} compact={compact} />
    </QueryClientProvider>,
  );
}

describe("DriveDock landscape Fit", () => {
  it("is rendered beside the head row's Fit and sends the same single take-size", async () => {
    rig.reply(200, { cols: 54, rows: 23, owner: "kb-term" });
    dock();
    const land = byId(m!.host, "kb-drive-fit-land");
    expect(land.textContent).toBe("Fit to phone");
    expect(land.classList.contains("kb-drive__fit-land")).toBe(true);
    click(land);
    await settle(10);
    expect(rig.urls()).toEqual(["/api/terms/abcd1234/take-size"]);
    expect(rig.calls[0].json).toEqual({ cols: 54, rows: 23, viewer: "ws-abc1234567" });
  });

  it("is also there in full screen, where the head row is folded away", () => {
    dock(true);
    expect(byId(m!.host, "kb-drive-fit-land")).toBeTruthy();
  });

  it("never takes focus: pointer and mouse down are default-prevented, and it is out of the tab order", () => {
    dock();
    const land = byId(m!.host, "kb-drive-fit-land") as HTMLButtonElement;
    expect(land.tabIndex).toBe(-1);
    const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
    land.dispatchEvent(down);
    expect(down.defaultPrevented).toBe(true);
  });
});
