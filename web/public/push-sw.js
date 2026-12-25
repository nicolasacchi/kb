// The service worker behind kb's push messages (docs/kb-term.md, "Push messages"). It shows a notification for a
// message and opens the terminal it names. It has no fetch handler: no page and no request goes through it.

/** The message, or null for one this worker does not know (a daemon that is newer than the worker). */
function read(event) {
  try {
    const m = event.data && event.data.json();
    return m && m.v === 1 ? m : null;
  } catch {
    return null;
  }
}

function sentence(m) {
  const name = (m && typeof m.name === "string" && m.name) || "A terminal";
  switch (m && m.kind) {
    case "asks":
      return `${name} needs you`;
    case "finished":
      return `${name} finished its turn`;
    case "restarted": {
      const n = Number.isInteger(m.count) && m.count > 0 ? m.count : null;
      const what = n === null ? "its terminals" : n === 1 ? "1 terminal" : `${n} terminals`;
      return `The machine restarted: ${what} can be reopened`;
    }
    case "notstarted":
      return `${name} did not start at its time`;
    case "unsent":
      return `${name} started, but its message was not sent`;
    case "test":
      return "This device gets messages from kb";
    default:
      return "Something in kb needs you";
  }
}

/** Safari takes the permission away from a worker that gets a message and shows nothing, whatever is open. */
function mustShow() {
  return /Safari/.test(self.navigator.userAgent) && !/Chrome|Chromium|Android/.test(self.navigator.userAgent);
}

async function show(event) {
  const m = read(event);
  // An open page says it itself, with a toast. Of a restart and of a timer it says nothing by itself.
  if (m && (m.kind === "asks" || m.kind === "finished") && !mustShow()) {
    const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
    if (pages.some((p) => p.visibilityState === "visible" && p.focused)) return;
  }
  const term = m && typeof m.term === "string" ? m.term : null;
  await self.registration.showNotification(sentence(m), {
    body: (m && typeof m.project === "string" && m.project) || "",
    // One per terminal: a newer one takes the place of the older, and rings again.
    tag: term ? `kb-term-${term}` : "kb-term",
    renotify: true,
    icon: "/icon-192.png",
    data: { term },
  });
}

async function open(term) {
  const path = term ? `/terminals/${encodeURIComponent(term)}` : "/terminals";
  const pages = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  const at = (p) => new URL(p.url).pathname;
  const there = pages.find((p) => at(p) === path);
  if (there) return void (await there.focus());
  // The page goes there itself (NotifyHost), so drafts and open terminals stay.
  const page = pages.find((p) => at(p).startsWith("/terminals"));
  if (page) {
    page.postMessage({ type: "kb-open-terminal", term });
    return void (await page.focus());
  }
  await self.clients.openWindow(path);
}

self.addEventListener("push", (event) => event.waitUntil(show(event)));
self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  event.waitUntil(open((event.notification.data && event.notification.data.term) || null));
});
