// The scenarios. Each takes a `Session` and returns `[{ scenario, values }]`. A scenario ends
// when the page shows what it has to show; a screen that never comes is an error, not a number.
import { tailMarker, turnMarker } from "./conversation.mjs";
import { until } from "./session.mjs";

export const HISTORY_LINES = { small: 200, large: 20_000 };
const CONVERSATION_TURNS = 600;
const TAIL_HELD = 200;
/** One minute of the page's three-second poll. */
const TAIL_POLLS = 20;
const AWAY_MS = 10_000;
/** The long list, and how many of it are visited. */
const MANY_TERMINALS = 20;
const TOUR = 9;
/** Typed one after the other on an empty line. The first letter is in no other line of the terminal. */
const KEYS = "qwertyuiopasdfghjklzxcvbnm";
const STREAM = { seconds: 10, perSecond: 50, lines: 60 };

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const median = (xs) => {
  const v = [...xs].sort((a, b) => a - b);
  const mid = v.length >> 1;
  return v.length % 2 ? v[mid] : (v[mid - 1] + v[mid]) / 2;
};
const sum = (rows, k) => rows.reduce((a, r) => a + r[k], 0);

/** Several switches as one result: times and costs per switch, traffic for all of them. */
const tour = (trips) => ({
  ownMs: median(trips.map((t) => t.ownMs)),
  rightMs: median(trips.map((t) => t.rightMs)),
  worstMs: Math.max(...trips.map((t) => t.rightMs)),
  settledMs: median(trips.map((t) => t.settledMs)),
  ...Object.fromEntries(["scriptMs", "layoutMs", "styleMs", "taskMs", "redraws", "mounts"].map((k) => [k, sum(trips, k) / trips.length])),
  ...Object.fromEntries(["kib", "requests", "sockets", "tickets", "takes", "unparks", "unparksEarly"].map((k) => [k, sum(trips, k)])),
  trips: trips.map((t) => t.rightMs),
});

/**
 * One sitting with three terminals: open one from the hub, switch to one never opened, go back to
 * the first after ten seconds in which it printed, then switch ten times between the three.
 */
async function switches(s) {
  const out = [];
  await s.load("/terminals", '[data-testid="hub-row"][data-term="t1"]');
  out.push({ scenario: "first-open", values: { ...(await s.openFromHub("t1")), ...(await s.memory()) } });
  out.push({ scenario: "switch-new", values: { ...(await s.switchTo("t2")), openSockets: s.daemon.openSockets } });

  const t1 = s.terminal("t1");
  for (const back = Date.now() + AWAY_MS; Date.now() < back; await sleep(500)) t1.print(2);
  t1.mark();
  await s.calm();
  out.push({ scenario: "switch-back", values: { ...(await s.switchTo("t1")), openSockets: s.daemon.openSockets } });

  await s.switchTo("t3");
  const trips = [];
  const ids = ["t1", "t2", "t3"];
  for (let i = 0; i < 10; i += 1) {
    // A line the reader has not seen yet: the kept screen alone is never the right one.
    const id = ids[i % ids.length];
    s.terminal(id).mark();
    await s.calm();
    trips.push(await s.switchTo(id));
  }
  out.push({ scenario: "ten-switches", values: { ...tour(trips), ...(await s.memory()) } });
  return out;
}

/** A long list: nine of twenty terminals one after the other, and back to the first the same way. */
async function switchMany(s) {
  await s.load("/terminals", '[data-testid="hub-row"][data-term="t1"]');
  await s.openFromHub("t1");
  const there = Array.from({ length: TOUR - 1 }, (_, i) => `t${i + 2}`);
  const back = Array.from({ length: TOUR - 1 }, (_, i) => `t${TOUR - 1 - i}`);
  const trips = [];
  for (const id of [...there, ...back]) {
    s.terminal(id).mark();
    await s.calm();
    trips.push(await s.switchTo(id));
  }
  return [{ scenario: "switch-many", values: { ...tour(trips), ...(await s.memory()) } }];
}

/** Ten seconds of output with the conversation closed. */
async function stream(s) {
  await s.load("/terminals", '[data-testid="hub-row"][data-term="t1"]');
  await s.openFromHub("t1");
  const t1 = s.terminal("t1");
  const before = await s.memory();
  const read = await s.meter();
  await s.page.evaluate(() => window.__kbPerf.framesStart());
  // A fixed schedule that catches up after a late timer: both bundles are sent the same bytes.
  const total = STREAM.seconds * STREAM.perSecond;
  const from = performance.now();
  for (let sent = 0; sent < total; ) {
    const due = Math.min(total, Math.floor(((performance.now() - from) / 1000) * STREAM.perSecond) + 1);
    for (; sent < due; sent += 1) t1.print(STREAM.lines);
    if (sent < total) await sleep(5);
  }
  const sentLine = t1.line;
  const marker = t1.mark();
  const shownLine = await s.page.evaluate(() => window.__kbPerf.lastLine("t1"));
  const at = await s.see("terminal", marker, "t1");
  const elapsed = performance.now() - from;
  const frames = await s.page.evaluate(() => window.__kbPerf.framesStop());
  const costs = await read();
  const after = await s.memory();
  return [
    {
      scenario: "stream",
      values: {
        lagMs: at.rightMs,
        behindLines: Math.max(0, sentLine - shownLine),
        ...costs,
        fps: frames.frames / (elapsed / 1000),
        over50: frames.over50,
        longestMs: frames.longestMs,
        heapGrowthMib: after.heapMib - before.heapMib,
        ...after,
      },
    },
  ];
}

/** The address of a terminal, opened twice: by a browser that has nothing of kb, and again with its cache filled. */
async function link(s, name, id, watch) {
  const out = [];
  for (const cache of ["empty", "filled"]) out.push({ scenario: `${name}-${cache}`, values: await s.openLink(`/terminals/${id}`, watch) });
  return out;
}

/** One key at a time, from the press to the frame that shows its letter. */
async function keyEcho(s) {
  await s.load("/terminals/t1", "[data-kb-term]");
  await s.see("terminal", s.terminal("t1").marker, "t1");
  await s.page.locator("[data-kb-term]").click();
  await s.rest();
  const trips = [];
  for (let i = 0; i < KEYS.length; i += 1) {
    trips.push(await s.measure({ what: "terminal", marker: KEYS.slice(0, i + 1), own: "t1:", from: "key" }, () => s.page.keyboard.press(KEYS[i])));
  }
  return [
    {
      scenario: "key-echo",
      values: {
        echoMs: median(trips.map((t) => t.rightMs)),
        worstEchoMs: Math.max(...trips.map((t) => t.rightMs)),
        scriptMs: sum(trips, "scriptMs") / trips.length,
        taskMs: sum(trips, "taskMs") / trips.length,
        trips: trips.map((t) => t.rightMs),
      },
    },
  ];
}

/** To the terminal with a conversation, by its own address. */
async function atConversationTerminal(s) {
  await s.load("/terminals/c1", "[data-kb-term]");
  await s.see("terminal", s.terminal("c1").marker, "c1");
  await s.rest();
}

/** Scroll up until every turn is loaded and the first prompt is on screen, as a reader does: the wheel, or the button when there is nothing left to scroll. */
async function readUpToThePrompt(s) {
  const list = s.page.locator('[data-testid="convview-scroll"]');
  const box = await list.boundingBox();
  await s.page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  const state = () => s.page.evaluate(() => window.__kbPerf.list());
  const more = async (held, timeoutMs) => {
    const from = performance.now();
    while (performance.now() - from < timeoutMs) {
      if ((await state()).held > held) return true;
      await sleep(30);
    }
    return false;
  };
  for (;;) {
    const { held, total, top } = await state();
    if (total === 0) throw new Error("the conversation says nothing about how many turns it holds");
    if (held >= total) break;
    if (top > 1) {
      await s.page.mouse.wheel(0, -1_000_000);
      if (await more(held, 3000)) continue;
    }
    await s.page.locator('[data-testid="convview-load-earlier"]').click().catch(async (e) => {
      // The button is gone once a load that was still running has brought the last turns.
      if ((await state()).held <= held) throw e;
    });
    if (!(await more(held, s.timeoutMs))) throw new Error(`no turn before turn ${total - held} of ${total} was loaded`);
    await s.page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  }
  // Loading keeps the reader's place, so the top may be some way up now, and rows that are measured
  // for the first time can move it again.
  for (const from = performance.now(); (await state()).top > 1; await sleep(50)) {
    if (performance.now() - from > s.timeoutMs) throw new Error("the top of the conversation was not reached");
    await s.page.mouse.wheel(0, -1_000_000);
  }
}

/** 600 turns under one prompt: opened, scrolled up to that prompt, then read down to the end. */
async function conversation(s) {
  const { newest } = s.daemon.capture;
  await atConversationTerminal(s);
  const opened = await s.openConversation(turnMarker(newest));
  const atOpen = await s.page.evaluate(() => window.__kbPerf.list());
  await s.calm();

  const readTop = await s.meter();
  const from = performance.now();
  await readUpToThePrompt(s);
  await s.see("conversation", turnMarker(0));
  const topMs = performance.now() - from;
  const top = await readTop();
  const atTop = await s.page.evaluate(() => window.__kbPerf.list());

  await s.calm();
  const readDown = await s.meter();
  const swept = await s.page.evaluate((o) => window.__kbPerf.sweep(o), { marker: turnMarker(newest), timeoutMs: s.timeoutMs });
  if (swept.error) throw new Error(swept.error);
  const down = await readDown();
  return [
    { scenario: "conversation-open", values: { ...opened, mounted: atOpen.mounted } },
    { scenario: "conversation-top", values: { topMs, ...top, mounted: atTop.mounted } },
    {
      scenario: "conversation-read",
      values: { readMs: swept.ms, ...down, frames: swept.frames, over50: swept.over50, longestMs: swept.longestMs, blank: swept.blank, ...(await s.memory()) },
    },
  ];
}

/** A minute of a working session whose last capture is 200 turns behind. */
async function tail(s) {
  await atConversationTerminal(s);
  await s.openConversation(tailMarker(TAIL_HELD));
  const before = await s.memory();
  const read = await s.meter();
  const first = s.daemon.net.tailPolls;
  await until(() => s.daemon.net.tailPolls - first >= TAIL_POLLS, `${TAIL_POLLS} polls of the live tail`, s.timeoutMs + TAIL_POLLS * 3000);
  await s.see("conversation", s.daemon.live.marker);
  const costs = await read();
  const after = await s.memory();
  return [
    {
      scenario: "tail",
      values: { ...costs, kibPerPoll: costs.tailKib / costs.tailPolls, heapGrowthMib: after.heapMib - before.heapMib, ...after },
    },
  ];
}

/**
 * What `run.mjs` can run: the scenario function, and what it is run over (`over`). What is not named there is
 * a desktop, a short history and no delay. `prefs`: stored settings of the browser.
 */
export const GROUPS = {
  switch: { run: switches, daemon: () => ({}), over: ["device", "history", "rtt"] },
  "switch-many": { run: switchMany, daemon: () => ({ terminals: MANY_TERMINALS }), over: ["device"] },
  "deep-link": { run: (s) => link(s, "link-terminal", "t1", s.screenOf("t1")), daemon: () => ({}), over: ["device", "rtt"] },
  "deep-link-conversation": {
    run: (s) => link(s, "link-conversation", "c1", { what: "conversation", marker: turnMarker(s.daemon.capture.newest) }),
    daemon: () => ({ turns: CONVERSATION_TURNS }),
    over: ["device", "rtt"],
    prefs: { "kb.term.openAs": "conversation" },
  },
  "key-echo": { run: keyEcho, daemon: () => ({}), over: ["rtt"] },
  stream: { run: stream, daemon: () => ({}), over: [] },
  conversation: { run: conversation, daemon: () => ({ turns: CONVERSATION_TURNS }), over: [] },
  tail: { run: tail, daemon: () => ({ turns: 40, tailHeld: TAIL_HELD }), over: [] },
};

/** Every condition to run. `o`: the picked groups (`only`), devices, histories and round trips (`rtts`). */
export function conditions(o) {
  const cells = [];
  for (const group of o.only) {
    const { over } = GROUPS[group];
    for (const device of over.includes("device") ? o.device : ["desktop"])
      for (const history of over.includes("history") ? o.history : ["small"])
        for (const rtt of over.includes("rtt") ? o.rtts : [0]) cells.push({ group, device, history, rtt });
  }
  return cells;
}
