// Every page address of the app has a way to it that a person can see, on a computer and on a phone. A new route in
// app.tsx fails here until it says where its way is; a way that is taken out of its component fails too.
import { describe, expect, it } from "vitest";
import { LISTS_TABS, NAV_ITEMS, tabBarItems } from "../../lib/navItems";

// Node's fs without Node typings (same trick as styles/tokens.palette.test.ts).
// eslint-disable-next-line @typescript-eslint/no-explicit-any
const fs = (globalThis as any).process.getBuiltinModule("node:fs") as {
  readFileSync(url: URL, enc: "utf8"): string;
};
const src = (rel: string): string => fs.readFileSync(new URL(`../../${rel}`, import.meta.url), "utf8");

/** A place that shows the way: the file under src/, and what in it leads there. */
type Way = [file: string, marker: string];
type Ways = { computer: Way; phone: Way } | { none: string };

const both = (file: string, marker: string): Ways => ({ computer: [file, marker], phone: [file, marker] });
const STRIP: Way = ["components/chrome/Header.tsx", "<DoorStrip"];
const SHEET: Way = ["components/chrome/NavList.tsx", "useNavItems()"];
const TABS: Way = ["components/chrome/BottomTabBar.tsx", "tabBarItems(state)"];

const PAGES: Record<string, Ways> = {
  "/": { computer: STRIP, phone: TABS },
  "/sessions": { computer: STRIP, phone: TABS },
  "/terminals": { computer: STRIP, phone: TABS },
  "/search": { computer: STRIP, phone: SHEET },
  "/memory": { computer: STRIP, phone: SHEET },
  "/lists": {
    computer: ["components/library/LibraryHead.tsx", "to={listsHref}"],
    phone: ["components/library/LibraryHead.tsx", 'withKb("/lists"'],
  },
  "/notes": both("routes/lists.tsx", "<ListsTabs />"),
  "/lists/:kb/:id": both("components/lists/ListCard.tsx", "to={detailHref}"),
  "/board/:kb/:listId": both("routes/listDetail.tsx", "href: `/board/${kb}/${id}`"),
  "/a/:kb/*": both("components/lists/EntryRow.tsx", "entryTrailHref("),
  "/sessions/:sid": both("components/worklog/WorklogGroup.tsx", "sessionTurnUrl("),
  "/replay/:kb/:sid": both("components/BiographyTab.tsx", "`/replay/"),
  "/slates": both("terminal/hub/HubMore.tsx", 'navigate("/slates")'),
  "/slates/:slug": both("routes/slates.tsx", "`/slates/"),
  "/dispatch": {
    computer: ["terminal/hub/HubMore.tsx", 'navigate("/dispatch")'],
    phone: ["terminal/hub/HubMore.tsx", 'data-testid="hub-dispatch"'],
  },
  "/guests": {
    computer: ["components/guests/GuestsDoors.tsx", 'data-testid="settings-guests"'],
    phone: ["components/chrome/NavList.tsx", "<GuestsNavRow"],
  },
  "/terminals/:id": both("terminal/hub/HubItem.tsx", "to={buildHubUrl({ id: term.id })}"),
  "/terminals/_review": both("routes/terminalsPage.tsx", "<ReviewDoor"),
  "/terminals/_ideas": {
    computer: ["routes/terminalsPage.tsx", "<IdeasDoor />"],
    phone: ["terminal/hub/HubPhone.tsx", "<IdeasItem"],
  },
  "/terminals/_compare": {
    computer: ["routes/terminalsPage.tsx", "<CompareDoor />"],
    phone: ["terminal/hub/HubPhone.tsx", "<CompareItem"],
  },
  "/terminals/_before-off": {
    computer: ["terminal/hub/HubMore.tsx", '"data-testid": "hub-before-off"'],
    phone: ["terminal/hub/HubMore.tsx", 'data-testid="hub-before-off"'],
  },
  "/send-file": {
    computer: ["routes/terminalsPage.tsx", '<UploadEntry variant="compact" />'],
    phone: ["routes/terminalsPage.tsx", '<UploadEntry variant="icon" />'],
  },
  "/settings": {
    computer: ["components/chrome/Header.tsx", 'to="/settings"'],
    phone: ["components/chrome/NavList.tsx", 'to="/settings"'],
  },
  "/anchors": {
    computer: ["components/chrome/Header.tsx", 'withKb("/anchors"'],
    phone: ["components/chrome/NavList.tsx", 'withKb("/anchors"'],
  },
  "/inbox": {
    computer: ["components/chrome/Header.tsx", 'to="/inbox"'],
    phone: ["components/chrome/BottomTabBar.tsx", 'to: "/inbox"'],
  },
  "/ambient": both("components/SinceYouLeft.tsx", "ambientSinceHref("),
  "/review-notes": both("routes/notes.tsx", 'to="/review-notes"'),
  "/day": { none: "an old address: it moves to the Worklog" },
  "/stale-anchors": { none: "an old address: it moves to /anchors" },
  "/w/p/:project": { none: "the way into a window of one project: it goes on at /terminals" },
  "/w/g/:group": { none: "the way into a window of one group: it goes on at /terminals" },
  "/term/:id": { none: "an old address: it moves to the terminal's page" },
};

const app = src("app.tsx");
const routes = [
  ...[...app.matchAll(/path="([^"]+)"/g)].map((m) => m[1]),
  ...[...app.matchAll(/\{\[((?:"[^"]+",?\s*)+)\]\.map\(\(path\)/g)].flatMap((m) =>
    [...m[1].matchAll(/"([^"]+)"/g)].map((q) => q[1]),
  ),
].filter((p) => p !== "*");

describe("a way to every page", () => {
  it("leads a caller without terminals to the boards and to Dispatch from the Worklog", () => {
    const aside = src("components/worklog/WorklogAside.tsx");
    expect(aside).toContain('to="/slates"');
    expect(aside).toContain("<DispatchLink />");
  });

  it("knows every route of the app, and no other", () => {
    expect([...new Set(routes)].sort()).toEqual(Object.keys(PAGES).sort());
  });

  it("finds each way where it says it is", () => {
    const lost: string[] = [];
    for (const [page, ways] of Object.entries(PAGES)) {
      if ("none" in ways) continue;
      for (const [device, [file, marker]] of Object.entries(ways)) {
        if (!src(file).includes(marker)) lost.push(`${page} on the ${device}: ${marker} is not in ${file}`);
      }
    }
    expect(lost).toEqual([]);
  });

  it("has a door for the five pages that have one, and a tab for three of them", () => {
    const doors = NAV_ITEMS.map((i) => i.href({ kb: null }));
    expect(doors).toEqual(["/terminals", "/sessions", "/", "/search", "/memory"]);
    expect(tabBarItems({ terminalAdmitted: true, blockedTerms: 0 })).toEqual([
      "terminals",
      "worklog",
      "library",
      "inbox",
      "more",
    ]);
    expect(LISTS_TABS.map((t) => t.href({ kb: null }))).toEqual(["/lists", "/notes"]);
  });
});
