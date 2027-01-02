// The service worker behind kb's push messages (docs/kb-term.md, "Push messages"). It shows a notification for a
// message and opens the terminal it names, or the Memory page for memories that wait for an answer. It has no fetch handler: no page and no request goes through it.

/** The message, or null for one this worker does not know (a daemon that is newer than the worker). */
function read(event) {
  try {
    const m = event.data && event.data.json();
    return m && m.v === 1 ? m : null;
  } catch {
    return null;
  }
}

const number = (v) => (Number.isInteger(v) && v > 0 ? v : 0);

/** What came in during the quiet hours: "3 finished, 1 asks you something". */
function digest(m) {
  const finished = number(m.finished);
  const asks = number(m.asks);
  const reopen = number(m.reopen);
  const said = [];
  if (finished) said.push(`${finished} finished`);
  if (asks) said.push(asks === 1 ? "1 asks you something" : `${asks} ask you something`);
  const told = number(m.told);
  if (told) said.push(told === 1 ? "1 has something to tell you" : `${told} have something to tell you`);
  if (reopen) said.push(`${reopen === 1 ? "1 terminal" : `${reopen} terminals`} can be reopened after a restart or a log out`);
  const stopped = number(m.stopped);
  if (stopped) said.push(`${stopped} stopped on a limit or an error`);
  const unsaved = number(m.unsaved);
  if (unsaved) said.push(unsaved === 1 ? "1 is not saved" : `${unsaved} are not saved`);
  if (m.timer === true) said.push("a timed launch went wrong");
  if (m.tocheck === true) said.push("memories wait for your answer");
  return said.length ? said.join(", ") : "something in kb needs you";
}

/** The names it has, and how many more there are. */
function named(m) {
  const names = Array.isArray(m.names) ? m.names.filter((n) => typeof n === "string" && n) : [];
  const more = number(m.finished) + number(m.asks) + number(m.told) + number(m.unsaved) + number(m.stopped) - names.length;
  return names.join(", ") + (names.length && more > 0 ? ` and ${more} more` : "");
}

function sentence(m) {
  const name = (m && typeof m.name === "string" && m.name) || "A terminal";
  switch (m && m.kind) {
    case "asks":
      return `${name} needs you`;
    case "finished":
      return `${name} finished its turn`;
    case "told":
      // What it told is the text below, unless that is not to be said.
      return typeof m.text === "string" ? name : `${name} told you something`;
    case "limit":
      return `${name} stopped: a limit of the plan is reached`;
    case "failed":
      return `${name} stopped on an error`;
    case "merged":
      return Number.isInteger(m.count) ? `${name} merged #${m.count}` : `${name} merged its pull request`;
    case "restarted": {
      const n = Number.isInteger(m.count) && m.count > 0 ? m.count : null;
      const what = n === null ? "Your terminals" : n === 1 ? "1 terminal" : `${n} terminals`;
      const busy = Number.isInteger(m.busy) && m.busy > 0 ? `, ${m.busy} had something running` : "";
      return `${what} can be reopened after a restart or a log out${busy}`;
    }
    case "notstarted":
      return `${name} did not start at its time`;
    case "unsent":
      return `${name} started, but its message was not sent`;
    case "unsaved":
      return `${name} is not saved any more`;
    case "memory":
      return `Memory is running out: the machine may stop ${name}`;
    case "tocheck":
      return number(m.count) === 1 ? "1 memory waits for your answer" : `${number(m.count) || "Some"} memories wait for your answer`;
    case "quiet":
      return `While it was quiet: ${digest(m)}`;
    case "test":
      return "This device gets messages from kb";
    default:
      return "Something in kb needs you";
  }
}

/** How much a notification says, as chosen in Settings (`notifyPref.ts`): "someone", "project", or all of it. */
async function choice() {
  try {
    const kept = await self.caches.match("/notify-says", { cacheName: "kb-notify-says" });
    return kept ? await kept.text() : "name";
  } catch {
    return "name";
  }
}

/** The message without what is not to be said. */
function only(m, says) {
  if (m === null || (says !== "someone" && says !== "project")) return m;
  const project = says === "project" && typeof m.project === "string" ? m.project : "";
  return { ...m, name: project ? `A terminal in ${project}` : "", project: "", names: [], text: undefined };
}

/** Safari takes the permission away from a worker that gets a message and shows nothing, whatever is open. */
function mustShow() {
  return /Safari/.test(self.navigator.userAgent) && !/Chrome|Chromium|Android/.test(self.navigator.userAgent);
}

async function show(event) {
  const got = read(event);
  const m = only(got, await choice());
  // An open page says it itself, with a toast, when a session asks, when its turn is over and when its agent told
  // something. Of the rest it says nothing.
  if (m && ["asks", "finished", "told"].includes(m.kind) && !mustShow()) {
    const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    if (pages.some((p) => p.visibilityState === "visible" && p.focused)) return;
  }
  const term = m && typeof m.term === "string" ? m.term : null;
  const quiet = m !== null && m.kind === "quiet";
  // The one message with a text: a line the agent wrote for the operator.
  const told = m !== null && m.kind === "told" && typeof m.text === "string" ? m.text : null;
  // Several terminals: the page that shows them one under the other.
  const review = quiet && term === null && number(m.finished) + number(m.asks) + number(m.stopped) > 0;
  // Memories that wait, and nothing of a terminal beside them.
  const memories = m !== null && (m.kind === "tocheck" || (quiet && m.tocheck === true && !review && term === null && number(m.reopen) + number(m.told) + number(m.unsaved) === 0 && m.timer !== true));
  // Not shown either: whose app a tap opens.
  const home = term && got ? { ...(typeof got.group === "string" ? { group: got.group } : {}), ...(got.project ? { project: got.project } : {}) } : {};
  // The tag is not shown: it goes by the message as it came.
  const line = got !== null && got.kind === "told" && typeof got.text === "string" ? got.text : null;
  await self.registration.showNotification(sentence(m), {
    body: told ?? (quiet ? named(m) : (m && typeof m.project === "string" && m.project) || ""),
    // One per terminal: a newer one takes the place of the older, and rings again. What an agent told keeps its place:
    // that its turn ended a moment later says less.
    tag: line !== null ? `kb-told-${term}-${line}` : term ? `kb-term-${term}` : quiet ? "kb-term-quiet" : memories ? "kb-memories" : "kb-term",
    renotify: true,
    icon: "/icon-192.png",
    // What the page needs to know of a tap, and to take the notice of a question away when it was answered: which kind
    // it is and when it came (not every browser tells the time of a notice).
    data: { term, review, ...(Object.keys(home).length ? { home } : {}), ...(memories ? { memories } : {}), ...(m && ["asks", "finished"].includes(m.kind) ? { kind: m.kind, at: Date.now() } : {}) },
  });
}

/** What a page answers in this time counts. */
const ANSWER_MS = 300;

/** Each page that knows the terminal says how well it fits there (PushHost.tsx). */
function answers(pages, term) {
  const asked = pages.map(
    (page) =>
      new Promise((resolve) => {
        const { port1, port2 } = new MessageChannel();
        const done = (said) => {
          clearTimeout(timer);
          port1.close();
          resolve(said && typeof said === "object" ? { page, fits: number(said.fits), url: said.url } : null);
        };
        const timer = setTimeout(() => done(null), ANSWER_MS);
        port1.onmessage = (e) => done(e.data);
        page.postMessage({ type: "kb-yours?", term }, [port2]);
      }),
  );
  return Promise.all(asked).then((all) => all.filter((a) => a !== null));
}

/**
 * Where the app of the terminal's group, else of its project, stands on this phone (`noteApp` in windowApp.ts); null
 * when there is none that was opened in the last two months. An address inside it opens in that app. Not in Firefox: it opens every notification in the browser.
 */
async function appOf(home) {
  if (!home || !/Android/.test(self.navigator.userAgent) || /Firefox\//.test(self.navigator.userAgent)) return null;
  try {
    const kept = await self.caches.match("/window-apps", { cacheName: "kb-window-apps" });
    const apps = kept ? await kept.json() : {};
    const app = (home.group && apps[`group:${home.group}`]) || (home.project && apps[`project:${home.project}`]);
    const fresh = app && Date.now() - app.at < 60 * 24 * 60 * 60 * 1000;
    return fresh && /^\/w\/[gp]\/[^/]+\/$/.test(app.base) ? app.base : null;
  } catch {
    return null;
  }
}

async function open(term, review, kind, home) {
  const path = term ? `/terminals/${encodeURIComponent(term)}` : review ? "/terminals/_review" : "/terminals";
  const all = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const app = term ? await appOf(home) : null;
  // Its app before a tab of the browser.
  const pages = app ? all.filter((p) => new URL(p.url).pathname.startsWith(app)) : all;
  // A group or project as an app has the same pages under a path of its own (windowApp.ts).
  const at = (p) => new URL(p.url).pathname.replace(/^\/w\/[gp]\/[^/]+(?=\/)/, "");
  const there = pages.find((p) => at(p) === path);
  if (there) return void (await there.focus());
  // The page goes there itself (NotifyHost), so drafts and open terminals stay.
  // One that shows it beside another terminal first.
  const beside = (p) => term !== null && new URL(p.url).searchParams.get("beside") === term;
  const hub = pages.filter((p) => at(p).startsWith("/terminals"));
  let page = hub.find(beside);
  if (!page && !app && term !== null && hub.length > 0) {
    // The window of its group, else of its project, else one of everything.
    const said = await answers(hub, term);
    const [best] = said.filter((a) => a.fits > 0).sort((a, b) => a.fits - b.fits);
    page = best && best.page;
    // Every window is about something else: none of them is taken from it.
    const fresh = !page && said.find((a) => typeof a.url === "string" && a.url.startsWith(`${path}?`));
    if (fresh) return void (await self.clients.openWindow(fresh.url));
  }
  page ??= hub[0];
  if (page) {
    page.postMessage({ type: "kb-open-terminal", term, ...(review ? { review } : {}), ...(kind === "asks" ? { kind } : {}) });
    return void (await page.focus());
  }
  await self.clients.openWindow(app ? app + path.slice(1) : path);
}

/** The Memory page asks one thing at a time. A page that stands there is used, no other one is led away. */
async function openMemories() {
  const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const there = pages.find((p) => new URL(p.url).pathname === "/memory");
  if (there) return void (await there.focus());
  await self.clients.openWindow("/memory");
}

// A new version of this file takes over at once, not when the last page of kb is closed: no page depends on it.
self.addEventListener("install", () => void self.skipWaiting());
self.addEventListener("push", (event) => event.waitUntil(show(event)));
self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const to = event.notification.data || {};
  event.waitUntil(to.memories === true ? openMemories() : open(to.term || null, to.review === true, to.kind, to.home));
});
